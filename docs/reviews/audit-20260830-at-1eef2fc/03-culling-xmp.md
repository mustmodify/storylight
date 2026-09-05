## Culling, XMP sidecars and Lightroom interop (XMP)

This area covers picking and rejecting in the Library (grid and stack drawer), the write-behind that turns catalog flags, labels and develop edits into `.xmp` sidecars, and the seed that reads sidecars back into the catalog on open, scan and import. The basic loop works, and no finding loses photo files. The weak point is that the write and read halves of the sidecar round trip do not recognise each other. Storylight re-imports its own sidecars as if they were foreign edits, and that breaks undo. It can also revert a fresh change, and it makes every open rewrite rows. Fix first: **XMP-1** (the self-re-import that deletes flag undo entries), **XMP-2** (the hidden drawer's keys flag the wrong photo in Develop), **XMP-3** (the drain reads state and stamps from separate snapshots, which can revert a flag on reopen) and **XMP-10** (flags disappear on reopen for paths with non-ASCII capitals).

### HIGH

**XMP-1 · Storylight re-imports its own sidecars on the next folder open, which breaks and deletes flag undo entries** — correctness · CONFIRMED · found by U10, U12, S04, X01, X02, P06 (×6)
- **Where:** `crates/catalog/src/lib.rs:2632` (also lib.rs:2645-2664 re-seed, lib.rs:386-391 `set_flag` stamp, lib.rs:2566-2584 `sidecar_mark_clean`, lib.rs:2676 develop re-seed, `app/src-tauri/src/main.rs:203-206` and 1611-1637 drain, `app/src-tauri/src/mutations/history.rs:106-118`, `app/src-tauri/src/library_cmds.rs:516` and 543, `ui/library.js:578-589`, `crates/catalog/src/xmp.rs:379-404`)
- **What:** The seed treats a sidecar as newer when the row's `edited_at` is older than the file's mtime. `set_flag` stamps `edited_at` at flag time, and the drain writes the sidecar at least 2 s later, so Storylight's own sidecar always looks newer. The next seed re-applies it: the flag value does not change, but `edited_at` is bumped and the flag's `last_change` becomes a fresh `sidecar-<uuid>`. Undo then sees "changed since", reports a conflict and deletes the history entry. Redo breaks the same way.
- **Scenario:** The user picks 5 frames, waits 2 s (the sidecars are written), merges two piles, then presses Ctrl+Z twice. The first undo reverts the merge and publishes `pile/changed`. The UI calls `library_open`, which seeds the folder. The second Ctrl+Z, meant for the picks, says "can't undo … those photos changed since" and removes the entry. Leaving the collection and coming back has the same effect. Every open after a drain also rewrites each drained photo's row, and the same mismatch re-seeds `develop_edits` after every develop drain.
- **Fix (recommendation):** Ignore sidecars Storylight wrote itself: record the written mtime in `mark_clean` (a `sidecar_mtime` column) and seed only when the file's mtime differs, or set the file's mtime to the row's `edited_at` after writing. Do not replace `last_change` when the seeded value equals the current one. Add a drain-then-seed test that expects no changes.
- **Verifier:** Reproduced by trace from `set_flag` through the drain, `seed_dir_from_sidecars` and `history::step`, and found no guard. The only seed test (`crates/catalog/tests/migration.rs:256-301`) sets the flag after the sidecar is written and never covers drain-then-seed. Flag values stay correct, so HIGH rather than CRITICAL: the damage is lost undo and redo history plus write amplification.

**XMP-2 · The hidden stack drawer's keyboard handler stays live in Develop and Analysis: P/X/U/C/Enter/arrows act on a frame that is not on screen** — correctness · CONFIRMED · found by U07, X06 (×2)
- **Where:** `ui/library.js:2480` (also library.js:2490-2510, 2471-2476 `editFocused`, 2207-2235 `applyFlag`/`advanceAfterFlag`, 2452-2469 `setCoverFromFrame`, 3109-3124 `openInDevelop`, 3247-3253 and 3263 Develop arrows, `ui/develop.js:1161-1162`)
- **What:** The only check on the drawer handler is that a `.stack-loupe` element exists; it does not check that the Library view is active. Opening a frame from the drawer switches views but leaves the loupe in the DOM, hidden. In Develop and Analysis every keystroke therefore also drives the hidden drawer. P/X/U flag the drawer's focused frame, C sets the collection cover without any feedback, and Enter/E on a focused Develop button reopens a different frame. Up/Down and the Info card's prev/next move only one of the two cursors. Opening with Enter gives Develop capture order while the drawer stays in ranked order.
- **Scenario:** On a scored pile whose ranked order differs from capture order, the user opens a frame with Enter, presses Right twice and then X. Develop shows capture-order frame 7, but the reject lands on ranked-order frame 3, which the user never saw. With auto-advance on (session opt-in, off by default), a double-click open followed by P twice also picks a frame the user never looked at.
- **Fix (recommendation):** Gate the drawer handler on `views.library` being active, as the grid handler at 2516 already does. If P/X in Develop is wanted, give Develop its own handler that flags `currentDevelopPath`.
- **Verifier:** Traced the loupe surviving `showView` (`main.js:361-385` only toggles classes) and found that no Develop handler stops propagation. Double-click plus Left/Right alone happens to stay in sync, which may be why this has gone unnoticed. Flags can be undone, so HIGH rather than CRITICAL.

### MED

**XMP-3 · sidecar_state reads the version stamps after the state, from separate snapshots, so a mid-drain change can be marked clean** — concurrency · CONFIRMED · found by X01, U10, S04 (×3)
- **Where:** `crates/catalog/src/lib.rs:2533` (also lib.rs:2529-2552, 1017-1025 `SidecarStamps` doc, 2564-2584 `mark_clean`, `app/src-tauri/src/main.rs:192-206`)
- **What:** `photo_flag_label`, `develop_get` and the two `edited_at` reads each check out their own reader, and the stamps are read after the state. If a flag or develop commit lands in between, the drain gets the old state with the new stamp. It writes the old state, and `mark_clean` matches the new stamp, so the newer value is never written out. The doc comment promises the opposite. Because that stale sidecar is newer than `edited_at`, the next open re-seeds the old value over the user's newer one (see XMP-1).
- **Scenario:** The drain is processing IMG_1 when the user changes P to X on it. The drain reads flag=Pick, the reject commits, the drain reads the new stamp, writes Pick and clears `xmp_dirty`. On the next open the catalog flips back to Pick, with a fresh `last_change`, so undo cannot recover it. The window is tens to hundreds of microseconds per drain, so this is rare. Develop's ~400 ms saves heal themselves except for the last save before the user stops.
- **Fix (recommendation):** Read flag, label, params, params_version and both `edited_at` values in one SELECT (photos LEFT JOIN labels LEFT JOIN develop_edits) on one reader, or read the stamps first inside one read transaction.
- **Verifier:** Both passes confirmed the race end to end. The reproduce pass argued for HIGH because the result is a silent revert; the context pass rated it MED because it is unlikely in real use. Side note from the verifier: the develop seed lookup at lib.rs:2672 binds the raw `path`, not `key` (see XMP-15).

**XMP-4 · Any Storylight develop row rewrites a Lightroom sidecar's crs:ProcessVersion to 11.0** — data-safety · CONFIRMED · found by U12, S04, X02 (×3)
- **Where:** `crates/catalog/src/xmp.rs:137` (also xmp.rs:289-313, 355-359, 562-567, 251, `docs/architecture/data.md:199-201`, `app/src-tauri/src/main.rs:1027`, `ui/develop.js:326`)
- **What:** `our_props` always claims `crs:ProcessVersion="11.0"` when params exist, and the merge strips and re-adds every claimed property. Lightroom's own value (e.g. 15.4) is therefore replaced. Sliders only claim non-zero values precisely to avoid this kind of clobbering, but ProcessVersion bypasses that rule. Once any develop row exists, even a later flag-only change rewrites it.
- **Scenario:** A raw edited in Lightroom Classic (PV 15.4) has only its profile changed in Storylight. The merged sidecar now says 11.0. Hypothesis, not checked in Lightroom: LR renders its settings under the older process or asks to update it.
- **Fix (recommendation):** Claim ProcessVersion only for a fresh sidecar, or when the existing sidecar has none. Never replace a foreign value.
- **Verifier:** Confirmed the ungated push and the strip-and-re-add, and that this contradicts the stop-gap rationale at xmp.rs:116-131. Lightroom's actual reaction is unverified.

**XMP-5 · Optimistic flag paint is never rolled back when flag/set fails or times out** — error-handling · CONFIRMED · found by U07, S04, X06 (×3)
- **Where:** `ui/library.js:2234` (also library.js:2216-2222 `applyFlag`, 2316-2323 `applyGridFlag`, `ui/bus.js:140-146`)
- **What:** Both flag paths update `flagMap` and repaint before sending the request, and their `.catch` only writes a log line. If the receiver errors, no `flag/changed` arrives and the screen keeps showing picks or rejects the catalog does not hold. Under "Hide rejects", frames stay hidden that are not actually rejected.
- **Scenario:** A catalog write fails (disk full, locked DB). The user rejects 30 frames and they vanish. On the next visit they are back, unflagged, and the only explanation is a log line.
- **Fix (recommendation):** On an error reply, restore the previous flag values, repaint and show a visible message. Do not roll back on the 60 s bus timeout, because the work may still complete.
- **Verifier:** Confirmed that `slog` only logs, and that `flag.rs:56` returns Err without publishing `flag/changed`. Added the timeout caveat.

**XMP-7 · Lightroom develop settings are parsed into crs_params but nothing applies them; the commit, test and docs say they are recovered** — correctness · CONFIRMED · found by U12, S04 (×2)
- **Where:** `crates/catalog/src/xmp.rs:586` (also xmp.rs:438-449, 583-593, 660-699, `crates/catalog/src/lib.rs:2668`, `docs/architecture/data.md:219-221`)
- **What:** `read_sidecar` builds `crs_params` (exposure, the 2012 sliders, crop and angle). Its only caller, the seed, reads only `params_json`, so `crs_params` is dropped. That includes the crop, which is plain geometry. The field doc, an xmp.rs:157 comment, the test name `lightrooms_settings_are_recovered_on_read`, commit 0829e86 and the TODO archive all say otherwise.
- **Scenario:** JW's folders with Lightroom crops and exposure (5,461 LR sidecars) open in Storylight uncropped and unedited, and nothing tells him the edits were read but not used.
- **Fix (recommendation):** Decide and record it: either seed `crs_params` (at least the crop) into `develop_edits`, marked as imported, or state in the docs that LR edits are not imported yet and file a TODO.
- **Verifier:** A repo-wide grep found no other reader of `crs_params`. The test checks only the parse. data.md itself makes no claim; the misleading claims are in the code comments and the TODO archive.

**XMP-9 · Recycling the raw of a RAW+JPEG pair leaves its sidecar behind; the JPEG becomes the owner and inherits the raw's flag and edits** — correctness · CONFIRMED · found by S04
- **Where:** `crates/catalog/src/xmp.rs:82` (also `app/src-tauri/src/library_cmds.rs:1584-1586`, `ui/library.js:108-121`, `crates/catalog/src/lib.rs:2616`)
- **What:** `owns_sidecar` decides ownership from whether a same-stem raw exists right now. Recycling the raw moves only the media file, so the JPEG becomes the owner of `IMG_0001.xmp`, and the next seed applies the raw's flag, label and params to it.
- **Scenario:** A CR3 that rawler cannot decode, with a JPEG beside it. The decode menu offers "Flag it as rejected", then "Delete…". On the next open the JPEG is seeded as rejected and, with "Hide rejects" on, it disappears.
- **Fix (recommendation):** Recycle (or rename aside) the sidecar along with a raw that owns it, or record ownership in the catalog instead of re-deriving it from the disk.
- **Verifier:** Confirmed the menu sequence and the ownership flip. Reversible, so MED.

**XMP-10 · UI looks flags up with Unicode toLowerCase but library_flags keys are ASCII-lowercased, so flags vanish on reopen for non-ASCII paths** — correctness · CONFIRMED · found by S04
- **Where:** `ui/library.js:2125` (also library.js:847, 2219, 2317, 2333, `crates/catalog/src/lib.rs:1428`, `crates/ingest/src/pathkey.rs:45`)
- **What:** `pathkey::canon` lowercases ASCII only, deliberately, to match SQLite `lower()`. `flagOf()` uses JS `toLowerCase()`, which also lowercases letters such as É. Keys loaded from `library_flags` therefore miss whenever a path contains an uppercase non-ASCII letter. Within one session it is hidden, because the UI writes its own keys with JS lowercasing.
- **Scenario:** A collection at `E:/Photos/ÉTÉ 2026/`. After reopening, no pick or reject badges show, and "Hide rejects" / "Picks only" filter nothing, even though the catalog holds the flags.
- **Fix (recommendation):** Use one key function on both sides: lowercase only ASCII in JS (`/[A-Z]/g`), or have the backend send canonical keys and look frames up by that key.
- **Verifier:** Confirmed the key mismatch. Same class as CODE-REVIEW-FINDINGS #7, on the JS side. `dimsMap` (library.js:1895) probably has the same mismatch.

**XMP-11 · Sidecars that cannot be written are retried forever every 30 s, and once more synchronously in the Exit handler on the event-loop thread** — main-thread · CONFIRMED · found by P-C2, P-C5 (×2)
- **Where:** `app/src-tauri/src/main.rs:1761` (also main.rs:175, 187-213, 1585-1587, 1610-1637, `crates/ingest/src/lib.rs:47-54`)
- **What:** A failed write leaves the row dirty and is logged once per session. Every ~32 s backstop pass retries it (`is_file`, a DB read, a sidecar read and merge, a failed temp create), and the user is never told that Lightroom will not see their picks. On exit, a full drain runs on the event-loop thread. The window is already gone by then, so the UI is not blocked, but on an offline NAS each `is_file` may wait for the SMB timeout. That would keep the process alive, and a relaunch would meet the single-instance guard (plausible, not measured).
- **Scenario:** 2,000 flagged frames on a locked SD card or a read-only share: about 2,000 failing attempts every 30 s for the whole session (estimated 1-3 s of I/O per pass, on a background thread). Hypothesis: on an external HDD or NAS this touches the drive often enough to stop it sleeping.
- **Fix (recommendation):** Back off per path or folder on failure, and show "sidecars could not be written to <folder>" once in the UI. Run the exit drain on a worker with a time budget, or skip it (rows stay dirty for the next launch). Lower the drain thread's priority.
- **Verifier:** The retry-forever part is confirmed. The exit drain is intended and documented (CONTRIBUTING.md:224), so the §6b claim is overstated. The process lingering on exit is plausible but unmeasured.
- Also covers XMP-34. That finding's premise is wrong: seeding writes `xmp_dirty=0`, so the comment at main.rs:1585-1587 is stale (see XMP-19). The backstop is still needed for rows that are dirty at startup (migration, ledger backfill, failures from the last session). Its retry-forever half is the same as above, and its other points (lower the thread priority, drive-wake hypothesis) are folded into this entry.

### LOW

**XMP-13 · The unparseable-sidecar backup is made only once, and a non-UTF-8 sidecar is neither backed up nor replaced, so its writes fail forever** — error-handling · CONFIRMED · found by U12, S04, X03 (×3)
- **Where:** `crates/catalog/src/xmp.rs:392` (also xmp.rs:19-21, 263, 368-370, 385-395, `crates/ingest/src/lib.rs:38-56`)
- **What:** The backup is made only if `.xmp.storylight-bak` does not already exist. Otherwise a second unparseable foreign file is overwritten with no copy. A UTF-16 sidecar fails `read_to_string` before the backup branch, so the write fails on every drain, contrary to the module doc.
- **Scenario:** Months after one backup was made, another tool writes a sidecar that quick_xml rejects, and the next flag change replaces it with no copy. Separately, a UTF-16 `.xmp` means Lightroom never receives picks for that photo.
- **Fix (recommendation):** Use timestamped backup names (or keep the newest few). Treat a read failure like a parse failure: back up the bytes, then write a fresh sidecar.
- **Verifier:** Confirmed both branches at xmp.rs:385 and 392-394.

**XMP-15 · Sidecar-seeded develop edits are stored under a case-preserved key, so collection_relink's binary prefix match strands them** — correctness · CONFIRMED · found by U10, X03 (×2)
- **Where:** `crates/catalog/src/lib.rs:2683` (also lib.rs:2617-2618, 2669-2675, 1300-1314, `crates/ingest/src/pathkey.rs:1-6`)
- **What:** The seed keys `develop_edits` with `pathkey::from_path` (case kept), while every other writer uses the canonical lowercase key. Lookups still work because the column is NOCASE, but `collection_relink`'s `substr(path,1,len)=?1` compares in binary, so mixed-case rows stay at the old path.
- **Scenario:** A seeded folder is moved and relinked. Its seeded develop rows are orphaned. Usually this heals itself, because the moved sidecar is seeded again on open. An edit is lost only if a later change was still undrained at the time of the move.
- **Fix (recommendation):** Key on `key` (canon) in the seed, add a migration that canonicalises existing `develop_edits.path` values, and optionally compare with `lower(...)` in relink.
- **Verifier:** Code matches. The verifier noted the self-healing and rated it LOW rather than MED. It also breaks the "every stored path is canonical" contract.

**XMP-16 · Comments narrate history and point at a moved TODO file** — comment-rule · CONFIRMED · found by U12, S04 (×2)
- **Where:** `crates/catalog/src/xmp.rs:169` (also xmp.rs:56-58, 118-135, 174-181, 660-663, 731-736, 762-764, `crates/catalog/src/lib.rs:4-6`, 2595-2600, 2621-2624, `app/src-tauri/src/main.rs:1576-1579`, `ui/library.js:909-913`)
- **What:** Comments describe past behaviour ("the last writer won", "used to blank", "Before the stop-gap", a dated corroboration). xmp.rs:169 cites `@TODO.md #92`, but TODO.md is now a "moved" stub. xmp.rs:133-135 says the untouched-vs-zero fix is "tracked with the read gap", but no open item tracks it.
- **Scenario:** A reader follows `@TODO.md #92` and finds only "# TODO — moved".
- **Fix (recommendation):** Rewrite these as current-behaviour statements and move the history into commit messages. Point #92 at the dev store, and file a todo for the untouched-vs-zero fix.
- **Verifier:** Each cited line confirmed. Conflicts with the comments-describe-current-only rule.

**XMP-17 · Lightroom banner's dismiss tooltip promises behaviour the code does not have** — ux · CONFIRMED · found by U22, U23 (×2)
- **Where:** `ui/index.html:1247` (also `ui/main.js:1342-1360`)
- **What:** The tooltip says "Dismiss until it next regains focus", but `lrWarningDismissed` re-arms only when Lightroom is not running, so a dismissal lasts for as long as Lightroom stays open.
- **Scenario:** The user dismisses the banner, edits in Lightroom and returns. The warning stays hidden, in exactly the concurrent-editing case it exists to warn about.
- **Fix (recommendation):** Change the tooltip to "Dismiss while Lightroom stays open", or re-arm the banner on focus. Product call for JW.
- **Verifier:** Confirmed at main.js:1351.

**XMP-18 · keyAction ignores modifier keys: Ctrl+C sets the collection cover, Ctrl+P picks, Ctrl+X rejects** — correctness · CONFIRMED · found by S04, U06 (×2)
- **Where:** `ui/library.js:310` (also library.js:292-293, 2494-2504, 2516-2525)
- **What:** `keyAction` matches `e.key` only, and the binding capture records Ctrl+Q as plain "q".
- **Scenario:** With 12 frames selected, the user presses Ctrl+X out of habit: all 12 are rejected and, under "Hide rejects", they vanish. Ctrl+C with a frame focused changes the collection cover.
- **Fix (recommendation):** Return null when Ctrl, Alt or Meta is held, unless the binding includes that modifier, and store modifiers in the capture.
- **Verifier:** Confirmed in both handlers. Flags and cover can be undone, so LOW.

**XMP-19 · Stale comments on the sidecar path: seed 'marks rows dirty', a pid-based tmp race, sidecars 'ride along' on import, CRF #38 open** — docs-drift · CONFIRMED · found by S04
- **Where:** `app/src-tauri/src/main.rs:1585` (also main.rs:165-167, `app/src-tauri/src/ingest_cmds.rs:346-347`, `CODE-REVIEW-FINDINGS.md:98-99`, `docs/architecture/data.md:219`)
- **What:** The seed sets `xmp_dirty=0`; the ledger backfill (lib.rs:1136) is what dirties rows silently. `write_atomic` adds a sequence number, so there is no pid-only tmp race. The ingest walk copies media only, so sidecars do not "ride along". CRF #38 is still listed open although TODO #160 fixed it. data.md omits that `library_open` and every `pile/changed` reload also seed.
- **Scenario:** A reader trusting ingest_cmds:346 believes LR sidecars are carried over on a folder import; they are left behind.
- **Fix (recommendation):** Correct each comment to the current behaviour and close CRF #38.
- **Verifier:** All sub-claims confirmed.

**XMP-20 · XMP sidecars are written into source-card folders added as collections, breaking 'Storylight never writes to a source card'** — correctness · CONFIRMED · found by X03
- **Where:** `app/src-tauri/src/main.rs:203` (also `crates/ingest/src/lib.rs:3-4`, `app/src-tauri/src/library_cmds.rs:1411-1424`, `app/src-tauri/src/ingest_cmds.rs:5-6`)
- **What:** `library_add_collection` accepts any folder, a card's DCIM folder included, and the drain has no removable-volume check.
- **Scenario:** The user culls an inserted card before importing and picks 50 frames; 50 `.xmp` files appear on the card.
- **Fix (recommendation):** Skip sidecar writes on removable volumes or under a DCIM root (rows stay catalog-only), or steer card folders to the Import screen.
- **Verifier:** Confirmed: only `is_dir` is checked and sidecars are on by default.

**XMP-21 · flag/set accepts any path, and the drain then writes or merges <stem>.xmp beside any existing file, media or not** — security · CONFIRMED · found by S04
- **Where:** `app/src-tauri/src/mutations/flag.rs:41` (also `app/src-tauri/src/main.rs:188-203`, `crates/catalog/src/xmp.rs:49-51`, 379-402)
- **What:** `flag/set` does not check that a path is a media file or a catalog photo. The drain then writes `<stem>.xmp` beside any existing file. A path that already ends in `.xmp` is merged in place, or backed up once and replaced.
- **Scenario:** `flag/set {paths:["C:/Users/jw/Documents/budget.xlsx"], flag:1}` creates `budget.xmp` beside it.
- **Fix (recommendation):** Reject non-media paths in `flag::handle`, and drain only media rows under a registered collection.
- **Verifier:** Confirmed. Needs a local bus or MCP client, so LOW.

**XMP-22 · Sidecar seeding changes flags without publishing flag/changed; flag.rs says every flag change publishes it** — docs-drift · CONFIRMED · found by S04
- **Where:** `app/src-tauri/src/mutations/flag.rs:5` (also `crates/catalog/src/lib.rs:2645-2653`, `ui/library.js:578-589`)
- **What:** The seed changes flags silently. The `pile/changed` reload re-seeds but never reloads flags, so the screen and MCP observers keep showing the old values.
- **Scenario:** Lightroom changes a pick while the collection is open. A pile undo re-seeds it to reject, but the grid keeps showing the pick until the collection is re-entered.
- **Fix (recommendation):** Have the seed return its real changes and publish `flag/changed` for them (only real ones, per XMP-1), or correct the doc.
- **Verifier:** Confirmed that `flagMap` loads only at library.js:780 and 837.

**XMP-24 · Removing a crop, or returning a slider to 0, leaves Storylight's earlier crs values in the sidecar, so Lightroom shows a crop the user removed** — correctness · CONFIRMED · found by S04
- **Where:** `crates/catalog/src/xmp.rs:163` (also xmp.rs:136-145)
- **What:** crs crop and slider values are claimed only when non-zero, so values Storylight itself wrote earlier are never cleared.
- **Scenario:** The user crops IMG_1, the drain writes `HasCrop=True`, then the user resets the crop. Lightroom still shows the photo cropped.
- **Fix (recommendation):** Record which crs properties Storylight wrote (e.g. a `storylight:CrsOwned` list) and clear only those.
- **Verifier:** Confirmed. Storylight itself is unaffected because `storylight:Params` wins on read. No decision is recorded.

**XMP-25 · XMP interop table and DevelopEdit doc predate the Detail sliders that now use Lightroom's own units** — docs-drift · CONFIRMED · found by R05
- **Where:** `crates/catalog/src/xmp.rs:418` (also xmp.rs:693, `app/src-tauri/src/main.rs:772`, 803-818, `docs/architecture/data.md:199-203`)
- **What:** `CRS_MAPPED` maps only Basic sliders, although sharpen and noise are now in Lightroom's units. A test comment says Sharpness "has no equivalent slider", which is no longer true. The `DevelopEdit` doc still says "The Basic panel's edit state", and data.md leaves out the crs crop round trip.
- **Scenario:** A photo sharpened to 80 in Storylight shows Lightroom's default 40 in Lightroom.
- **Fix (recommendation):** Map Sharpness, SharpenRadius, SharpenEdgeMasking, LuminanceSmoothing and ColorNoiseReduction, or record a decision not to (JW's call), and fix the three stale docs.
- **Verifier:** Confirmed each mismatch.

**XMP-26 · read_sidecar ignores element-form properties** — correctness · CONFIRMED · found by U12
- **Where:** `crates/catalog/src/xmp.rs:539` (also xmp.rs:539-571, 355-359)
- **What:** The merge strips both attribute and element forms, but the reader looks only at attributes, so `<xmp:Label>Red</xmp:Label>` or `<xmpDM:pick>1</xmpDM:pick>` is never seeded.
- **Scenario:** A folder whose sidecars were written by exiftool (element form by default) seeds no labels, despite SPEC L-5.3's interop promise.
- **Fix (recommendation):** Also capture the text child of a start element whose (uri, local) the reader handles.
- **Verifier:** Confirmed that the reader ignores Text children.

**XMP-27 · Two raws sharing a stem (CR3 + DNG) both own the one sidecar and still collide** — correctness · CONFIRMED · found by S04
- **Where:** `crates/catalog/src/xmp.rs:76` (also xmp.rs:68-69, `docs/architecture/data.md:213-217`)
- **What:** Any raw owns its sidecar and `dng` is a raw extension, so a CR3 and a DNG with the same stem share one `.xmp`.
- **Scenario:** The user picks the CR3 and rejects the DNG. The sidecar keeps whichever drained last, and after a rebuild both frames carry that flag.
- **Fix (recommendation):** Pick a deterministic owner (e.g. prefer the non-DNG) and document this case.
- **Verifier:** Confirmed. Uncommon.

**XMP-28 · write_atomic renames without fsyncing the temp, so a power cut can leave a zero-filled sidecar where Lightroom's data was** — data-safety · CONFIRMED · found by X02
- **Where:** `crates/ingest/src/lib.rs:38` (also `crates/catalog/src/xmp.rs:401`, `app/src-tauri/src/main.rs:1239`)
- **What:** The temp file is renamed with no `sync_all` in between, so after power loss the name can point at zero-filled data. `copy_to_temp` in the same file does sync. The same function also writes `~/.claude.json`.
- **Scenario:** A power cut just after a merge leaves `IMG_0001.xmp` unparseable. The next write backs up the junk once and replaces the file with a Storylight-only sidecar, losing Lightroom's fields.
- **Fix (recommendation):** Call `sync_all` on the temp file before the rename.
- **Verifier:** Confirmed. Needs a power loss before the cache flushes.

**XMP-30 · flag::set does about six statements per photo plus an O(n^2) dedupe while holding the catalog writer** — perf · PLAUSIBLE · found by U27
- **Where:** `app/src-tauri/src/mutations/flag.rs:81` (also flag.rs:83, `crates/catalog/src/lib.rs:385`, 1325)
- **What:** Each path runs `flag_of`, `last_change`, `set_flag` (which includes an unindexable `collection_for_photo` scan) and `set_last_change`, all uncached, with an O(n²) dedupe, inside one writer transaction.
- **Scenario:** Flagging a whole ~1,500-frame collection likely holds the writer for 200-300 ms (estimated, not measured), during which other writers, including the window-thread `develop_save`, would wait. A single-frame keystroke is unaffected.
- **Fix (recommendation):** Dedupe with a HashSet, resolve `collection_id` once per batch, and use `prepare_cached`.
- **Verifier:** The mechanism is real. The collections table is small, so each scan is cheap. The figure and the window-thread effect are unverified.

**XMP-31 · Clearing a label would never reach the sidecar, and the seed would bring the old label back** — correctness · PLAUSIBLE · found by U12
- **Where:** `crates/catalog/src/xmp.rs:108` (also xmp.rs:101-107, `crates/catalog/src/lib.rs:2639-2652`, `docs/architecture/data.md:198`)
- **What:** `xmp:Label` is claimed only when a label is set, so a cleared label would likely stay in the file, and the newer mtime would let the seed re-apply it. This is latent: nothing writes `label_slot` except the seed.
- **Scenario:** Once a label UI exists, the user clears "Red", and on the next open the label comes back.
- **Fix (recommendation):** Record that Storylight wrote the label (e.g. `storylight:Label`) and remove `xmp:Label` on clear when it matches, or document the trade-off in data.md.
- **Verifier:** The trade-off is deliberate and documented in code (xmp.rs:101-107). It cannot happen today.

**XMP-32 · owns_sidecar does 30 filesystem probes per non-raw file on every read and write** — perf · PLAUSIBLE · found by U12
- **Where:** `crates/catalog/src/xmp.rs:82` (also xmp.rs:380, 517, `crates/catalog/src/lib.rs:2616`)
- **What:** For a JPEG, TIFF or PNG, it probes 15 raw extensions in lower and upper case (the uppercase pass is redundant on Windows), and in the seed this happens inside the writer lock for every non-raw that has a sidecar.
- **Scenario:** A 1,000-frame JPEG folder with sidecars likely adds 0.3-0.6 s of writer hold per open on local NTFS (verifier's estimate; the finding said 0.6-1.5 s), and more on a network share.
- **Fix (recommendation):** Pass in the set of stems from the `read_dir` the seed already does, and keep `owns_sidecar(path)` as a wrapper for single-file callers.
- **Verifier:** The mechanism is real. Per-probe cost unmeasured.

**XMP-33 · Each pick or reject keystroke repaints the whole collection grid 3-4 times** — perf · PLAUSIBLE · found by P02
- **Where:** `ui/library.js:2207` (also library.js:1772-1780, 2175-2203, 2250-2262, 2330-2341)
- **What:** `applyFlag` and then the `flag/changed` handler each run `applyFlagFilter` (three calls per key; four with auto-advance), plus a full `paintGridFlags`, even under the "All" filter where nothing can change.
- **Scenario:** Holding P/X at key repeat in a 1,300-frame collection likely costs 5-15 ms per key (unmeasured), a large share of a frame on the hottest loop. Incremental repaints would likely bring it under 1 ms.
- **Fix (recommendation):** Repaint only the touched paths, skip grid-wide filtering under "All", and coalesce to one repaint per rAF.
- **Verifier:** The redundancy is confirmed (three calls per key; auto-advance is off by default). `applyFlagFilter` walks groupings, not frames. The timing is unmeasured.

### NIT

**XMP-35 · Misplaced and mis-attached doc comments in the reader and fixed name lengths in fresh_sidecar** — style · CONFIRMED · found by U12
- **Where:** `crates/catalog/src/xmp.rs:552` (also xmp.rs:221-228, 428-430)
- **What:** The crs-arm comment sits above the `HasCrop` arm. `SidecarRead`'s doc carries `read_sidecar`'s "Returns None" sentence. `fresh_sidecar` passes magic lengths 9 and 7.
- **Scenario:** The comment at 552 describes the arm at 562, not the arm directly below it.
- **Fix (recommendation):** Move both comments to the right places, and derive the name lengths or use `BytesStart::new` plus `push_attribute`.
- **Verifier:** Confirmed at :552-562, :428-430, :223 and :227.

### Already tracked, still true

- **XMP-6 · Sidecar seeding holds the catalog write lock while it reads and parses every .xmp in the folder** (MED, main-thread) — tracked as CODE-REVIEW-FINDINGS #21 / TODO #94, but those cover the parse cost only; **holding the lock is not tracked**. CONFIRMED, found by U10, P04. The writer is taken at `crates/catalog/src/lib.rs:2601`, before the `read_dir` loop, so on every open, scan and `pile/changed` reload, flag/set, develop_set and the window-thread `develop_save` wait behind about 0.2-0.6 s of stats and parsing (estimated; longer on USB or network disks). Fix: walk and parse with no lock, then take the writer only for the upsert. The verifier also suggests the `pile/changed` reload need not re-seed at all.
- **XMP-8 · XMP crs crop is written in Storylight's rotated/flipped display frame, and quarter-turns and flips are not exported** (MED, correctness) — tracked as TODO #92, which covers only the angle sign (the LR round-trip test has never been run); the rotate/flip export gap is not tracked. CONFIRMED, found by S05. `our_props` (`crates/catalog/src/xmp.rs:159-186`) writes display-space insets with no orientation, so Lightroom shows the photo unrotated with the crop on the wrong edges.
- **XMP-12 · Reader prefers storylight:Flag/Params over xmpDM:pick/crs even when they disagree, so Lightroom's later changes are ignored** (MED, correctness) — related to TODO #93 (Lightroom and Storylight open at once). PLAUSIBLE, found by U12, S04. This depends on Lightroom keeping the storylight namespace when it rewrites a sidecar, which is untested (TODO #92). If it does, a reject made in Lightroom after Storylight's first write is likely ignored, and is written back over Lightroom's value on that photo's next drain.
- **XMP-14 · Seeding a Lightroom colour label matches by exact name against Storylight's default names, so every LR label is dropped and the slot is set to NULL** (LOW, correctness) — related to TODO #111 (label UI). CONFIRMED, found by U10, S04. Latent until a label UI exists. The fix needs a decision from JW on how Lightroom colour names map to slots.
- **XMP-23 · The rename guard covers slider keys only; crop and straighten keys are still looked up by bare string** (LOW, test-gap) — tracked as CODE-REVIEW-FINDINGS #35 (partial). CONFIRMED, found by U12. `develop_edit_keys_exist` (`app/src-tauri/src/main.rs:1824-1838`) does not pin `crop_*` or `straighten`. The local `CROP_KEYS` at xmp.rs:482 is not used by the test.
- **XMP-29 · Sidecar writer thread has no panic isolation; a panic silently stops sidecar writes and makes the exit flush panic** (LOW, error-handling) — tracked as CODE-REVIEW-FINDINGS #36. PLAUSIBLE, found by U13. No reachable panic was found, so the trigger is unproven. The thumb-sweep "low-priority thread" comment (`main.rs:1468-1471`) is a confirmed mismatch: nothing lowers that thread's priority.
