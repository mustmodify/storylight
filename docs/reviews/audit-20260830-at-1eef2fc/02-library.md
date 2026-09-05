## Library, collections and piles (LIB)

This area covers the Library root, collection open and grouping scan, pile drawers and pile edits, Home/Welcome tiles, and the catalog code behind them (`library_cmds.rs`, `crates/library`, the pile parts of `crates/catalog`, `mutations/pile.rs` and friends, `ui/library.js`). The core flows work, but there is one data-loss path and a cluster of state bugs. Most of the state bugs come from the same few causes: path-keyed catalog rows that are never re-keyed, UI replies applied without checking which collection is open, pause/resume addressed by whatever is open at resume time, and two different meanings of a "Frame" or "pile" depending on where it came from. Several first-open costs (full-JPEG thumbnail decodes, full-raw EXIF reads, scans sharing one pool) explain most of the "Grouping 0/N" stalls. Fix first: **LIB-1** (New collection strands flags, edits and sidecars), **LIB-4** (a full re-scan turns every draft pile into loose singles), **LIB-3** (parent collections show child-folder photos as phantom tiles) and **LIB-12** (P/X/U in Develop flag the hidden drawer's frame).

Where two input findings described the same defect, the lower id is kept and the other is folded in ("Also covers"). Findings whose tracking reference does not actually cover them (the reference only says "related", "partial", or "this gap is new") stay in the severity sections with the reference noted.

### CRITICAL

**LIB-1 · "New collection from N photos" moves the originals but leaves their flags, labels, develop edits and .xmp sidecars behind** — data-safety · CONFIRMED · found by U16, X02, X04, X05, S03, P04, X03, U10 (×8)
- **Where:** `app/src-tauri/src/library_cmds.rs:1521` (copy loop 1505-1516, step 3 at 1521-1522, delete at 1527-1531, stale doc at 1437); `crates/catalog/src/lib.rs:83-98`, `:136-143` (path-keyed `photos` and `develop_edits`); `crates/catalog/src/lib.rs:1286-1316` (`collection_relink`, which already solves this for whole folders); `crates/catalog/src/xmp.rs:49`; `ui/library.js:2575-2594`
- **What:** `library_new_collection` copies and verifies each selected file, then deletes the source. It only detaches the files from source piles and registers the new folder. It never re-keys the `photos`, `develop_edits` and `recents` rows to the new paths, and never copies the `.xmp` sidecar. If step 3 fails, the verified copies stay in the destination and every retry is refused as "A non-empty folder already exists".
- **Scenario:** A user picks, labels and edits 40 frames, then runs "New collection from 40 photos…". In the new collection they open unflagged with default develop settings. The old rows sit under paths that no longer exist, and the sidecars are orphaned in the source folder, so neither `seed_dir_from_sidecars` nor Lightroom can recover the state. From the user's side the edits are lost.
- **Fix (recommendation):** In one transaction with `collection_add`, re-key `photos` (including `collection_id`), `develop_edits` and `recents` per moved file, as `collection_relink` does per folder. Copy-verify the owning sidecar (`xmp::owns_sidecar`) with each file and remove it with the original in step 4. Call `cleanup()` on a step-3 error. Fix the "SAVE the ledger" comment.
- **Verifier:** Traced end to end from the context-menu item to the catalog writes. No relink, re-key or sidecar copy exists anywhere on the path, and nothing prunes the stranded rows. CRITICAL kept because the edits are unreachable from the UI, even though the rows still exist.
- Also covers LIB-2 (U07): the action is a plain `invoke`, not a Bus request, so it is not recorded or undoable, and the menu text never says files are moved. Also covers LIB-15 (P-C2, rated HIGH): old rows still marked `xmp_dirty` can later make the sidecar writer write `.xmp` files next to raws that are gone.

### HIGH

**LIB-3 · images_of matches every subfolder, so a parent collection shows its child collections' photos as tiles with wrong paths** — correctness · CONFIRMED · found by U16, U10, P04 (×3)
- **Where:** `crates/catalog/src/lib.rs:1663` (images_of 1658-1672); `app/src-tauri/src/library_cmds.rs:458-498` (read_piles), `:391-405` (frame_of), `:461-462` (cap_by); compare `crates/catalog/src/lib.rs:1853-1857` (photo_summary_in)
- **What:** `images_of` filters by a path prefix with no direct-child restriction, so every descendant row matches. `read_piles` turns each unpiled one into a singleton whose path is rebuilt as `<parent>/<bare filename>`, which does not exist or names a different file. Capture times are keyed by bare filename, so a child row can overwrite a parent's.
- **Scenario:** 2025/Safari has twelve child collections. After Safari/Butterflies has been opened once, opening Safari adds every Butterflies frame as an ungrouped tile at the end of the grid with a broken thumbnail. If the camera counter repeats, the tile shows (and a flag targets) a different Safari frame.
- **Fix (recommendation):** Limit `images_of` to direct children with the sargable range plus the `instr(...,'/') = 0` check `photo_summary_in` uses, or filter on `collection_id`. Add a nested-collection test.
- **Verifier:** Path traced and scenario holds; this is JW's own folder layout. HIGH, not CRITICAL: a wrong-file flag needs a filename collision.

**LIB-4 · Full re-scan (library_scan / scan_now) with existing piles turns every draft pile into loose singletons** — correctness · CONFIRMED · found by S03, U16 (×2)
- **Where:** `app/src-tauri/src/library_cmds.rs:563` (scan_now → apply_stored 212-215 → persist_draft_piles 255-296); `crates/catalog/src/lib.rs:2123-2146` (piles_for, no draft flag), `:491-503` (replace_draft_piles); `crates/library/src/lib.rs:847-853` (extract_pile sets is_pile); `ui/library.js:2588`; `docs/async.md:162-166`
- **What:** `piles_for` returns draft and kept piles alike, and `apply_stored` marks every one `is_pile=true`. The non-incremental persist then deletes all draft piles and gives their photos loose entries. `completed_grouping` then reports the folder complete, so it is never regrouped.
- **Scenario:** A collection with 150 draft piles; the user moves 10 frames out with "New collection", and the UI awaits `library_scan` on the source. The grid comes back as the kept piles plus about 1,300 loose singles, and stays that way. The only recovery, "Reset to drafts", also discards kept piles, merges and splits.
- **Fix (recommendation):** After a move, refresh with `read_piles`/`library_open`, not a full scan. Extract only kept piles in `apply_stored` (carry the draft flag, or use `piles_of`). Make `scan_now` match docs/async.md. Add a test that drafts survive `scan_now`.
- **Verifier:** Traced from the UI action to the catalog writes; holds as stated. The claim about the unused `library_new_pile`/`library_dissolve_pile` commands doing the same was not verified.

**LIB-5 · A departed collection's grouping scan holds the shared index pool, so the visible collection's scan waits until it nearly finishes** — sequencing · CONFIRMED · found by S03, P06 (×2)
- **Where:** `crates/library/src/lib.rs:500` (also 317-330, 356-376); `app/src-tauri/src/library_cmds.rs:636-642`, `:760-762`; `ui/library.js:787-845`; `docs/async.md:135-143`
- **What:** Every scan runs `index_pool().install(par_iter)`. Rayon workers take local and stolen work before injected jobs, so a second collection's scan starts only when the first runs out of stealable work. A scan the user has left keeps full priority; `control/pause` is only sent for the open collection's own path.
- **Scenario:** Open a fresh 1,800-raw import A, leave after 300 frames, open fresh import B. B shows "Grouping 0 / N" until most of A is fingerprinted, estimated 30-130 s. Pausing or demoting A while B scans would give B its first partial in about 0.5-1 s (estimated), with A still finishing afterwards.
- **Fix (recommendation):** Pause or demote departed scans while the visible collection scans, e.g. a "visible" generation the workers check per frame, or per-scan priority queues on the index pool.
- **Verifier:** Reproduced the path; the wait is roughly 70-95% of A's remaining work, so the 130 s figure is an order-of-magnitude estimate. JW's recorded intent ("continue at low priority") was never built. Related: TODO #168, #186 and the async-design memory, none of which track scan-versus-scan priority.

**LIB-6 · The EXIF pass starts first on every collection open and shares the index pool, so a first visit's grouping scan queues behind it** — sequencing · CONFIRMED · found by U18, P06 (×2)
- **Where:** `crates/library/src/lib.rs:582` (read_exif_under), `:332-343` (why chore_pool exists); `ui/library.js:746-754`; `app/src-tauri/src/library_cmds.rs:1252-1313`
- **What:** `enterCollection` fires `library_exif` before `library_open`. `read_exif_under` runs on `index_pool`, the pool the scan uses a moment later, and does not call `wait_for_scans`. This is the exact contention `chore_pool` was created to prevent.
- **Scenario:** First open of a fresh 1,797-raw import. The EXIF pass gets the whole `library_open` duration as a head start and holds all index workers. Because rawler reads the full CR3 raw payload (LIB-8), that is minutes of disk reads before the scan's first fingerprint, not the 1.8 s best case.
- **Fix (recommendation):** Run `read_exif_under` on `chore_pool()` with `wait_for_scans()`, or start `library_exif` from `afterGrouping`. Correct the comments at lib.rs:561 and library_cmds.rs:1256 that call it a background chore.
- **Verifier:** Confirmed against rayon-core 1.13's `find_work` order; happens on every first open of an import. Partly tracked: TODO #186 names the fix direction but not the pool-queueing mechanism.
- Also covers LIB-39 (P01, P07): same mechanism, with the note that the health gate cannot see disk busyness and that `load_captures` on the same pool is dead.

**LIB-7 · Home pile tile opens the pile's drawer and then closes it again (focusFrame applied twice)** — correctness · CONFIRMED · found by U06, P02 (×2)
- **Where:** `ui/library.js:866` (second expand 866-872, first expand 815-821, toggle guard 2019-2021, re-entry branch 774-785, tile 4044); `app/src-tauri/src/library_cmds.rs:838-847`
- **What:** `enterCollection(c, focusFrame)` calls `expandStack` after `library_open` and again after the scan. `expandStack` toggles, so the second call closes the drawer the first opened. The re-entry branch never uses `focusFrame`.
- **Scenario:** Click a kept-pile tile on Home for a fully grouped collection. The drawer opens, `completed_grouping` returns within milliseconds, and the drawer shuts. With ungrouped files the drawer pops back open (or replaces another one) when the scan ends; with a scan in flight the tile lands on the grid with no drawer.
- **Fix (recommendation):** Consume `focusFrame` once (set it to null after the first expand), skip the post-scan expand if `openGrouping` already equals the key, and handle `focusFrame` in the re-entry branch from the cached groupings.
- **Verifier:** Confirmed; the tile's whole purpose fails in its common case. Could reasonably be MED since one more click opens the pile.

**LIB-8 · EXIF pass reads each CR3's entire raw data just to learn its width and height** — perf · CONFIRMED · found by P07
- **Where:** `crates/ingest/src/capture.rs:212`; rawler-0.6.0 `src/decoders/cr3.rs:250-252`, `src/lib.rs:208-213`; `crates/library/src/lib.rs:566-590`; `app/src-tauri/src/main.rs:458`
- **What:** `raw_metadata` calls `raw_image(..., dummy=true)` for the size. In rawler 0.6's CR3 decoder that allocates and reads the whole raw sample before checking `dummy`, though the size comes from the already-parsed CMP1 header.
- **Scenario:** EXIF pass on a 1,797-frame CR3 collection at first open: about 80 GB read, about 150 s at 530 MB/s (estimated), competing with the grouping scan for the disk. Every Develop Info card also reads about 45 MB.
- **Fix (recommendation):** Take dimensions from the CR3 CMP1 box (small BMFF read) or the embedded JPEG's SOF; never call `raw_image(dummy)` on CR3. Fix the "cheap, without decoding pixels" comments in capture.rs and docs/architecture/data.md.
- **Verifier:** Confirmed against the rawler 0.6.0 source the build pins. Figures are estimates. Tracking: archived TODO #186 marked this "Unconfirmed" and the current TODO.md no longer lists it, so it needs re-tracking.

**LIB-9 · Every cold 320 px thumbnail (grouping scan, thumb://, sheets) decodes the full 45 MP embedded JPEG, then resizes it** — sequencing · CONFIRMED · found by P03
- **Where:** `crates/ingest/src/lib.rs:423` (to_rgb8 copy at 425, thumbnail() at 441, same copy at 542); `crates/library/src/lib.rs:281`; `app/src-tauri/src/main.rs:1416`; `crates/library/src/sheet.rs:81`; rawler-0.6.0 `src/decoders/cr3.rs:358-370`
- **What:** rawler's CR3 decoder implements only `full_image`, so every "thumbnail" is the full-size camera JPEG decoded at full resolution, then copied (`to_rgb8`, about 134 MB) and resized. A 320 px tile needs about 1/100 of those pixels.
- **Scenario:** First open of a 1,300-frame CR3 folder not imported through Storylight: about 1,300 × 0.443 s / 5 threads ≈ 115 s of "Grouping n/1300" (estimated from the measured 443 ms/frame). A DCT-scaled decode or the CR3 PRVW JPEG would be about 60-100 ms (PRVW about 15 ms) per frame, roughly 15-25 s total (estimated).
- **Fix (recommendation):** Add a small-preview path (scaled JPEG decode or CR3 PRVW) for sizes up to ~1024; keep the full decode only for sharpness. Use `into_rgb8` at lib.rs:425 and :542 now (free, safe). Re-check tone/rubric values before switching, since tone is measured from this thumbnail.
- **Verifier:** Confirmed through all three entry points; the savings are estimates and JPEG-backend DCT-scaling support needs checking.

**LIB-10 · Grouping scan fingerprints in rayon range order, so the first screen of piles fills last and arrivals are appended out of time order** — sequencing · CONFIRMED · found by P07
- **Where:** `crates/library/src/lib.rs:501`; `ui/library.js:1324-1343`, `:1188-1202`; `app/src-tauri/src/library_cmds.rs:706-737`
- **What:** `par_iter` splits the file list into ranges, so five workers fingerprint five separate stretches and the top of the grid is done one frame at a time by one worker. Partials hold piles from scattered times; `applyPartialLive` appends new piles at the end and auto-scrolls to them, so late piles appear before early ones until the final render.
- **Scenario:** Cold first open of 1,797 frames: the first screen (~40 frames) completes in about 18 s instead of about 3.5 s with an in-order shared cursor (both estimated), and the grid fills out of time order meanwhile.
- **Fix (recommendation):** Replace `par_iter` with an in-order queue (an `AtomicUsize` cursor inside the index pool, or small ordered batches); keep the pause check inside the loop. `with_max_len(1)` alone does not fix it.
- **Verifier:** Mechanism confirmed. The reproduce check would rate it MED (transient, final result correct); the context check kept HIGH because it is on every cold first open.

**LIB-11 · Every sharpness-pass completion wipes the pick/reject badges off all grid cards** — correctness · CONFIRMED · found by U07
- **Where:** `ui/library.js:1989` (updateCovers), `:1974-1980` (refreshRanking), `:2289-2292` (paintGridFlags), `:1114-1135` (groupingInnerHtml)
- **What:** `updateCovers` replaces each card's innerHTML with markup that has no flag span, and nothing repaints the flags afterwards.
- **Scenario:** Open any collection with picks or rejects. The cards show ⚑3 ✕2, then `library_quality` replies (every visit) and the counts vanish until the next flag change or pile edit. It looks like the picks were lost.
- **Fix (recommendation):** Call `paintGridFlags()` (and `applyFlagFilter()`) at the end of `refreshRanking`, or have `updateCovers` swap only the sheet images.
- **Verifier:** Reproduced; display only, catalog flags and the flag filter are intact.

**LIB-12 · The drawer's keyboard handler stays live in Develop and Analysis, so P/X/U flag the hidden drawer's frame, not the photo on screen** — refactor · CONFIRMED · found by R02
- **Where:** `ui/library.js:2480` (handler 2480-2511), `:2471-2476` (editFocused, capture order), `:1745` (dblclick, ranked order), `:3247-3253`; `ui/develop.js:1159-1162`; `ui/analysis.js:216-221`
- **What:** The drawer handler only checks that `.stack-loupe` exists, not which view is active. The drawer stays in the DOM (hidden) in Develop, and Develop keeps its own position, so the two cursors drift apart.
- **Scenario:** Open a ranked pile, double-click frame A, step to B with the Info card arrow (or open with Enter, which passes capture order while the drawer is ranked). Press P: frame A, not B, is flagged, and nothing in Develop shows it. E/Enter in Develop jumps to the drawer's frame; C sets the cover from it.
- **Fix (recommendation):** Gate the handler on the Library view being active and give it a name; if P/X/U should work in Develop, add a Develop binding on `currentDevelopPath`. Longer term, one key dispatcher routed by view.
- **Verifier:** Confirmed; a silent wrong flag in a common flow, reversible by undo.

**LIB-13 · Opening a Welcome filler photo leaves developContext from an earlier pile, so title, Info, Analysis, arrows and decode-ahead target the wrong photos** — correctness · CONFIRMED · found by S14
- **Where:** `ui/library.js:4030` (filler onclick), `:3109-3124` (openInDevelop), `:3194-3200`, `:3221-3244`; `ui/analysis.js:86-88`, `:204-214`
- **What:** Fillers call `openInDevelop(path)` with no grouping, and `developContext` is only replaced when a grouping is passed and is never cleared. Everything that reads it uses the old pile.
- **Scenario:** Open pile A at frame 12, go to Welcome, click a filler from collection B. The viewport shows B, but title, Info and Analysis name A's frame 12; ArrowRight opens A's frame 13; prefetch decodes A's neighbours; Esc returns to A. Switching Develop → Analysis → Develop silently replaces B with A's frame.
- **Fix (recommendation):** Always set `developContext` in `openInDevelop`: a single-frame context (or null plus a `currentDevelopPath` fallback) when no grouping is given; better, resolve the filler's collection and pile through `library_describe` as pile tiles do. Name the two entry points distinctly.
- **Verifier:** Reproduced; edits still save to the right file (keyed on `currentDevelopPath`), so wrong display and navigation, not data loss.
- Also covers LIB-16 (P-C6; adds that on a true first run Analysis says "Open a photo" while one is open) and LIB-59 (R02, MED; suggests naming `openFrameInPile` / `openSinglePhoto`).

**LIB-14 · One collection opened by different path spellings misses its in-flight scan and starts a second one that starves behind the first (likely TODO #186's "Grouping 0 of N")** — concurrency · CONFIRMED · found by S03
- **Where:** `ui/library.js:773` (also 493, 760, 833, 4015-4025); `ui/main.js:764`; `app/src-tauri/src/library_cmds.rs:36-38`, `:146`; `crates/library/src/lib.rs:760-762`; `app/src-tauri/src/mutations/cover.rs:19`; `crates/ingest/src/lib.rs:878`
- **What:** `c.path` is backslashed keep-case from Import Open, lowercased canonical from Home tiles, and forward-slash keep-case from the Library root, and `library_describe` echoes whatever it is given. `inflightScans`, `groupingsCache` and `here()` compare raw strings; `pathkey_of`, `grouping_key` and `cover::key` each normalise differently.
- **Scenario:** Open a fresh import from the Import screen, go Home, click the same collection's tile. `inflightScans` misses, so a second full scan starts; it likely sits at 0 behind the first (rayon scheduling, not measured), and the first scan's events are dropped by the generation filter. The bar shows "Grouping 0 of 1797". The same split also loses the cached piles and stops `control/pause` reaching the scan.
- **Fix (recommendation):** Normalise once at the UI boundary (`library_describe`/`CollCard` return `canon_keep_case`; UI keys by `heldKey()`/`samePath`). Use `pathkey::canon` in `pathkey_of`, `grouping_key` and `cover::key`. TODO #168's per-folder owner would fix the duplicate scan by construction.
- **Verifier:** Duplicate scan confirmed by tracing, also via Home → Library root. The starvation and the #186 link remain hypotheses. Related: TODO #186 (proposed root cause), TODO #168.

### MED

**LIB-17 · home_data enumerates each recent folder three times and stats every file, and collection_image_counts re-reads every catalog folder on each Home visit** — perf · CONFIRMED · found by S02, S03, P07, U16, P01, S14 (×6)
- **Where:** `app/src-tauri/src/library_cmds.rs:1089` (home_data), `:952-953` (is_media_file → is_file), `:960-973` (scene_samples), `:1037-1046` (sample_frames), `:1187-1203` (collection_image_counts); `crates/library/src/lib.rs:106-138`; `ui/library.js:3465-3491`
- **What:** For up to 10 recents, `home_data` walks each folder three times with about three stats per file, and `collection_image_counts` lists and stats every file in every collection. `showHome` refetches both on every visit, and the splash waits for `home_data`.
- **Scenario:** Ten recent shoots of 2,000 frames: about 60k stats, estimated 0.5-2 s warm on SSD, much more on HDD, every Home visit; 300 collections add 300 more listings. A recent on an offline NAS can stall about 20 s, past the 14 s splash limit.
- **Fix (recommendation):** One pass per folder using `DirEntry` metadata, or take counts, dates and samples from the `photos` table and touch disk only for presence. Cache counts and refresh on scan/import. Time-box offline volumes.
- **Verifier:** Confirmed; runs on the async pool, not the window thread; the comment "Cached across visits" at library.js:3469 is misleading. Magnitudes estimated.
- Also covers LIB-67 (P-C6): each reply also triggers a full Welcome rebuild.

**LIB-18 · "Delete…" on an undecodable file deletes it permanently and silently on drives without a Recycle Bin, while the dialog promises it can be undone** — data-safety · CONFIRMED · found by U16, X02, X03, X04, X05 (×5)
- **Where:** `app/src-tauri/src/library_cmds.rs:1609` (recycle 1595-1620, command 1576-1590); `ui/library.js:129-142`
- **What:** `SHFileOperationW` is called with `FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT` and no `FOF_WANTNUKEWARNING`. On a volume with no Recycle Bin (SD card, flash drive, network share, bin disabled, or a file over the bin's size cap) the shell deletes permanently and reports success.
- **Scenario:** A collection registered on a card or NAS has an undecodable frame. The user picks Delete, reads "This can be undone from the Recycle Bin", confirms, and the original is gone.
- **Fix (recommendation):** Add `FOF_WANTNUKEWARNING`, or better check the volume (`GetDriveTypeW`/`SHQueryRecycleBinW`) or use `IFileOperation` with `FOFX_RECYCLEONDELETE`, and refuse or reword the dialog as a permanent delete (main.js:1028 already has that wording for cards).
- **Verifier:** Mechanism confirmed; breaks SPEC N-4. Reproduce check rated HIGH; context check downgraded to MED because it needs a non-bin volume plus a rare undecodable file plus an explicit Delete.
- Also covers LIB-64 (P-C4).

**LIB-19 · "New collection" re-clusters the whole source collection from scratch when its piles are already correct** — sequencing · CONFIRMED · found by X06, P02, P04, R05 (×4)
- **Where:** `ui/library.js:2588`; `app/src-tauri/src/library_cmds.rs:526-570` (library_scan → scan_now), `:1521`, `:239-276`; `crates/catalog/src/lib.rs:491-503`
- **What:** After the move, the UI awaits `library_scan`: sidecar seed, full fingerprint of every remaining frame, and a rewrite of every draft pile. `pile_detach_files` has already made the stored piles correct.
- **Scenario:** Moving 50 frames out of 4,000: roughly 1-4 s of work (verifier's estimate; the finding's "4 s or more" overstates it), the draft arrangement and user order are replaced, and history keeps uuids that no longer exist. This is also the trigger for LIB-4.
- **Fix (recommendation):** Return `read_piles(source)` from `library_new_collection`, or have the UI call `library_open`; keep full re-clusters for explicit Reset.
- **Verifier:** Confirmed; async, so the window thread is not blocked; less common flow, so MED.

**LIB-20 · A pile edit can leave a grouping scan paused forever, which stalls every later scan, the EXIF pass and all chores** — concurrency · CONFIRMED · found by S03, S08, X01, X06 (×4)
- **Where:** `ui/library.js:527` (pauseBackground 527-530), `:605-617` (pileUpdate), `:2686-2714` (frame drag); `app/src-tauri/src/library_cmds.rs:659-678`; `crates/library/src/lib.rs:500-513`, `:376-380`
- **What:** `pauseBackground` reads `openCollection.path` each time it is called. The resume in `finally` therefore goes to whichever collection is open after the awaited pile request, or nowhere if none is. The scan's workers spin in `while pause` with no timeout, holding every index-pool thread, and `SCANS_RUNNING` stays above zero so every chore waits.
- **Scenario:** While a 1,300-frame collection is grouping, the user drops frames on a stack and immediately goes back to the Library root or into another collection. That collection never finishes grouping, other scans and the EXIF pass queue behind the parked workers, and sharpness, stats and analysis chores stall, in practice until restart.
- **Fix (recommendation):** Capture the path when pausing and resume that same path. Add a Rust-side lease (auto-resume after N seconds without renewal), logged on expiry.
- **Verifier:** Confirmed, downgraded to MED: the window is one short pile/update round trip, and a later pile edit in the same collection would resume it. Side bug: with `openCollection` null the drag handler throws at 2696/2705 and shows "Could not update piles" though the edit succeeded.
- Also covers LIB-45 (U16; webview reload during the request has the same effect) and LIB-49 (U18; corrects the trigger: `renderLibraryRoot`, not `showHome`, nulls `openCollection`).

**LIB-21 · Every pile undo reloads through library_open, which reparses every sidecar while holding the writer** — perf · CONFIRMED · found by U06, S03, S09, P02 (×4)
- **Where:** `ui/library.js:582` (listener 576-589); `app/src-tauri/src/library_cmds.rs:512-518`; `crates/catalog/src/lib.rs:2591-2616`
- **What:** The `pile/changed` listener refreshes with `library_open`, which seeds sidecars before `read_piles`. The seed takes the writer mutex and parses every sidecar before checking freshness.
- **Scenario:** Three Ctrl+Z presses in a culled 1,300-frame folder run three full seeds, estimated 0.3-0.7 s each warm and seconds cold. Flag writes and the synchronous `develop_save` queue behind the writer meanwhile.
- **Fix (recommendation):** Reload with a read-only `read_piles` command on `pile/changed`; and/or parse outside the writer lock and lock only for the writes.
- **Verifier:** Confirmed; seeding on an undo reload can also re-seed flags from stale sidecars. The backend parse cost is tracked as CODE-REVIEW-FINDINGS #21; the UI's choice of `library_open` for the refresh is not. See also LIB-23.

**LIB-22 · Home's pile tiles (random_piles) are the newest draft clusters, not the user's kept piles** — correctness · CONFIRMED · found by P04, U16, S02 (×3)
- **Where:** `app/src-tauri/src/library_cmds.rs:1117` (1114-1125, field at 1031); `crates/catalog/src/lib.rs:2118-2146`; `ui/library.js:3890`; `docs/app.md:78`
- **What:** `piles_all()` returns drafts and kept piles, `GroupingPile` has no draft flag, and `home_data` takes the ten highest ids. Every scan inserts new drafts, so those win. The comment says "Manual piles", docs/app.md says "kept piles", and the field is named `random_piles` though it is not shuffled.
- **Scenario:** The user names piles in an old shoot, then opens a new 1,300-frame import. Home shows ten arbitrary draft stacks from the new shoot and none of the user's piles.
- **Fix (recommendation):** Add a `WHERE draft=0` accessor (with a SQL `LIMIT`), order by creation, and rename to `kept_piles` in HomeData, library.js and the ui-smoke stub.
- **Verifier:** Confirmed; re-rated MED from HIGH since only Home's showcase is wrong. `piles_all` also loads every pile's members to keep ten.

**LIB-23 · The collection grid waits for the sidecar seed on every visit, including the reload after every pile undo or redo** — sequencing · CONFIRMED · found by P01, P03, P06 (×3)
- **Where:** `app/src-tauri/src/library_cmds.rs:516` (also 223, 543); `crates/catalog/src/lib.rs:2591-2616`; `ui/library.js:801-814`, `:578-589`; `app/src-tauri/src/ingest_cmds.rs:348`
- **What:** `library_open` seeds sidecars, then reads piles, so stored piles (a few ms) cannot paint until every `.xmp` is parsed. The same command is the post-undo reload, and Reset seeds again.
- **Scenario:** First visit this session to a Lightroom-culled folder of about 2,000 frames: estimated 0.2-0.6 s warm, seconds cold, before the grid; each pile Ctrl+Z repaints that much later.
- **Fix (recommendation):** Have `library_open` return `read_piles` immediately and run the seed as a chore that publishes `flag/changed` for what it changed; never seed on the `pile/changed` reload.
- **Verifier:** Confirmed, but "every visit" is overstated: same-session revisits paint the cache first. Rated MED. Parse cost tracked as CODE-REVIEW-FINDINGS #21; the ordering is not tracked.

**LIB-24 · prune_excluded_collections tests every ancestor of the path, so a library under "_X" or ".X" loses all registered collections on every startup** — correctness · CONFIRMED · found by U10, S10, U35 (×3)
- **Where:** `crates/catalog/src/lib.rs:2735` (2734-2751, is_excluded_dir 2787-2793, walk 2807-2812); `app/src-tauri/src/main.rs:1558`
- **What:** The prune runs `is_excluded_dir` over every path component, including the drive and every ancestor, while the scan only excludes folders below the root. Any registered collection with no kept pile under such an ancestor is deleted on launch, cascading its drafts, positions and loose placements.
- **Scenario:** Library root `D:/_Archive/Photography`: every registered collection without a kept pile is deleted each launch and re-registered on the next open, so the arrangement is regrouped every session. Flags survive (path-keyed).
- **Fix (recommendation):** Test only components below the library root (or only the final component).
- **Verifier:** Confirmed; whether JW's real root has such a component is unverified. Related: TODO #90.

**LIB-25 · cached_signature permanently caches an all-zero signature on any thumbnail failure, including transient ones** — error-handling · CONFIRMED · found by X04, U18, S14 (×3)
- **Where:** `crates/library/src/lib.rs:281` (259-290); compare `crates/library/src/analysis.rs:282-285`
- **What:** On any `thumbnail_cached` error, `Signature::default()` is written to the cache under path+mtime+size and never retried until the file changes. `analysis::measure` guards against this; the signature path does not.
- **Scenario:** Antivirus or a sync client holds a freshly imported raw during the first scan. Its signature is stored as zeros, and on every later full cluster it groups with other failures or dark frames until its mtime changes.
- **Fix (recommendation):** Cache only on success, or on failure only when the file opened and its stamp is unchanged; add a decoder version to the key.
- **Verifier:** Confirmed; less common path. Note from LIB-137's verifier: an unplugged drive is guarded (metadata read fails first, nothing written); the real triggers are sharing locks, the metadata-to-decode window, and decoder gaps. Entered frames are skipped by incremental scans, so it bites on first placement and full re-clusters.
- Also covers LIB-137 (P-C1) and LIB-146 (P-C6).

**LIB-26 · A pile/reset or pile/update reply is painted into whatever collection is open when it arrives** — correctness · CONFIRMED · found by X01, U07, S08 (×3)
- **Where:** `ui/library.js:1498` (Reset 1491-1508), `:605-614` (pileUpdate), `:2690-2705` (drag-drop), `:2588-2590` (New collection), `:582-585` (pile/changed reload); compare `:708-716` (sendOrder has the guard)
- **What:** After awaiting the request, these handlers assign `groupings` and render without checking the user is still in that collection; the drag-drop and reload paths also write `groupingsCache` under the new `openCollection.path`.
- **Scenario:** Click Reset to drafts on a 4,000-frame collection (seconds), open another collection B. A's piles render under B's header; a merge there sends `pile/update` with B's path and A's filenames. The drop path poisons B's cache, so the next visit to B shows A's piles. If the user went to the root, the reload throws.
- **Fix (recommendation):** Capture the path before the await; afterwards return (or only update the cache for the captured path) unless `samePath(openCollection?.path, path)`.
- **Verifier:** Confirmed for Reset and drag-drop; `pileUpdate` keys its cache correctly but still renders into B. Whether the backend rejects A's filenames under B's path was not checked.
- Also covers LIB-38 (X06, U06): the `pile/changed` reload, New collection and rename-promote have the same missing check.

**LIB-27 · The Similarity slider does nothing once a collection has been grouped** — correctness · CONFIRMED · found by U07, S03, X06 (×3)
- **Where:** `ui/library.js:1513` (1513-1518), `:773-785`; `app/src-tauri/src/library_cmds.rs:600-609`, `:838-847`, `:748`
- **What:** The slider re-enters the collection with new params. `completed_grouping` returns stored piles before params are read; an in-flight scan is re-adopted without the params; a partial scan only clusters unplaced photos.
- **Scenario:** Drag Similarity from normal to very loose on a grouped collection: the label changes and the same piles reload. Only Reset to drafts (which drops kept piles) applies it. SPEC.md:150 and TODO #140 say the slider is a full re-cluster.
- **Fix (recommendation):** Make the slider send `pile/reset` (or a variant that keeps kept piles) with the new params through the normal request/undo path.
- **Verifier:** Reproduced end to end; reproduce check kept HIGH, context check lowered to MED (tuning control, nothing lost). The slider value also resets on restart.

**LIB-28 · ArrowUp/ArrowDown move one frame, not a row, in the drawer (gridCols always returns 1)** — correctness · CONFIRMED · found by U07, P02, R02 (×3)
- **Where:** `ui/library.js:2429` (gridCols), `:2490-2491`; `ui/index.html:1028-1031`; `docs/app.md:201-202`
- **What:** `gridCols` reads `gridTemplateColumns`, but the drawer is now flex-wrap justified rows, so the value is "none" and the column count is 1.
- **Scenario:** In a 40-frame drawer with six per row, ArrowDown moves to the next frame on the same row, like ArrowRight. docs/app.md promises Up/Down by a row.
- **Fix (recommendation):** Pick the target by geometry (nearest figure in the next row by x), or record row indices in `layoutDrawer`.
- **Verifier:** Confirmed; both a behaviour bug and a docs mismatch.

**LIB-29 · Scan generation numbers are reused after a re-adopt, so a different collection's scan events are accepted** — concurrency · CONFIRMED · found by U06, S03, P02 (×3)
- **Where:** `ui/library.js:775` (also 787, 791, 916, 939, 959, 163, 494-497)
- **What:** Re-entering a collection whose scan is running sets `scanGen` back to that scan's older id, so the next fresh entry's `++scanGen` can reuse an id another running scan owns. Listeners filter only on `sid === scanGen`.
- **Scenario:** A (gen 1) and B (gen 2) both scanning; back to A; open fresh C, which gets gen 2. B's partials paint into C's grid and are cached under C's path. In a second variant, returning to a collection whose `library_open` is still pending starts two scans of the same folder.
- **Fix (recommendation):** Keep a monotonic `nextScanId` separate from the adopted id that listeners and `here()` compare against.
- **Verifier:** Both scenarios hold; needs two long first-time scans plus a re-adopt, so MED. Effects of a merge on leaked piles were not traced. The TODO #186 link is weak (#186's symptom is dropped events, this is wrongly accepted ones).

**LIB-30 · Library root and sub-collection tiles show mtime dates, and the child tile's portrait comment is false** — correctness · CONFIRMED · found by U16, U18 (×2)
- **Where:** `app/src-tauri/src/library_cmds.rs:69` (53-70), `:101-115`; compare `:1090`, `:1106-1109`; `crates/library/src/lib.rs:125-129`, `:882`; `ui/library.js:449`
- **What:** `home_data` and `library_describe` apply EXIF dates; `library_collections` and `library_child_collections` do not, and sort by mtime. The child path sets `portrait: None` with the comment "no catalog handle here" though `cat` is in scope.
- **Scenario:** A folder that arrived by copy shows its real shoot date on Welcome but the copy date (and a different sort position) on the Library root, and sorts wrongly in its parent's child strip.
- **Fix (recommendation):** One `CollCard` builder (EXIF dates plus orientation counts) shared by `home_data` and child collections; apply EXIF dates in `library_collections` before sorting.
- **Verifier:** Confirmed for dates and order. Correction: child tiles are never probed for orientation, so the "six thumbnail loads per tile" part does not happen. Related: TODO #60 (marked done for the other paths).

**LIB-31 · Incremental scan reports progress against the whole folder, and announces scan/done before the piles are saved** — correctness · CONFIRMED · found by U16, S03 (×2)
- **Where:** `app/src-tauri/src/library_cmds.rs:622` (also 636-642, 712-721, 753, 792-803, 809-829)
- **What:** `total` counts every file while progress counts only the ungrouped ones being fingerprinted. The bar sits near 0 then jumps; the remaining-time estimate is inflated so even short incremental scans stream partials (which hold only new photos, see LIB-60); the per-frame perf warning can't fire; `scan/done` is published before `persist_and_read`.
- **Scenario:** Add 20 photos to a grouped 4,000-photo folder: "Grouping 0 / 4000" fills to 0.5%, a partial with only the 20 new photos replaces `groupings`, and the log reports 0.1 ms/frame.
- **Fix (recommendation):** Use the attempted count as total; merge partials with stored piles or skip them on incremental scans; publish `scan/done` after persisting, with the persisted count.
- **Verifier:** Confirmed as traced.

**LIB-32 · Pile names live in two stores, and pile/name is addressed by the anchor key instead of the uuid, so a stale name follows the anchor file** — refactor · CONFIRMED · found by R05, S03 (×2)
- **Where:** `app/src-tauri/src/mutations/name.rs:57` (also 1-7, 67); `app/src-tauri/src/library_cmds.rs:504-505`; `crates/library/src/lib.rs:743`, `:760-762`, `:862-868`; `crates/catalog/src/lib.rs:2250-2296`; `app/src-tauri/src/mcp.rs:152-166`; `ui/library.js:1119`; `docs/architecture/data.md:177-182`
- **What:** A name is written to the `names` table (keyed `dir|first filename`) and to `piles.name`. `read_piles` re-applies `names` by key, so the name follows whichever file is first. Reset never deletes `names` rows. data.md says the key is display-only, not identity.
- **Scenario:** Name pile A "Sunset", then drag its earliest frame out: that single photo is now labelled "Sunset" (singles are meant to be unnameable). Drag it into pile B instead and B's grid card reads "Sunset" while Home shows B's real name. MCP `name_pile` must run `read_piles` just to map uuid to key.
- **Fix (recommendation):** Make `piles.name` the only store, change `pile/name` to `{uuid, name}`, migrate grouping-scope `names` rows, and keep `names` for import events only.
- **Verifier:** Traced in code; confirmed.

**LIB-33 · Reset to drafts on a missing folder destroys every kept pile and records no undo** — data-safety · CONFIRMED · found by U27, S09 (×2)
- **Where:** `app/src-tauri/src/mutations/pile.rs:103` (102-129); `crates/catalog/src/lib.rs:2250-2296`; `app/src-tauri/src/library_cmds.rs:549-562`; `crates/library/src/lib.rs:474-475`; `ui/library.js:1497-1502`
- **What:** `handle_reset` commits the structure reset, then scans. If the scan fails, `?` returns before the history entry and `pile/changed` publish, so the "before" snapshot is dropped and the UI keeps showing piles that no longer exist.
- **Scenario:** The collection's external drive is unplugged (reachable via restore-last-location, Home tiles, or unplugging while open). Reset fails with "collection folder is missing"; kept piles are gone, Ctrl+Z has nothing to undo, later edits fail with "pile not found".
- **Fix (recommendation):** Check the folder exists first, or push history (with `before`) in the same transaction as the reset, before the scan. Publish `pile/changed` on failure too.
- **Verifier:** Confirmed; reproduce check rated HIGH, context check MED (the user did ask for a reset; what's lost is the undo, on an uncommon path). A concurrent `pile/update` between snapshot and reset can also be missing from `before`.

**LIB-34 · Streaming partials update a growing pile in place but leave its handlers bound to the old grouping object** — correctness · CONFIRMED · found by U06, X06 (×2)
- **Where:** `ui/library.js:1297` (also 1293, 1335), `:1696-1711` (wireGrouping closures), `:2772-2906`, `:625-626`
- **What:** When a pile grows and the badge updates in place, `wireGrouping` is not re-run, so click, drag, rename and scrub still use the previous snapshot's frames and key.
- **Scenario:** During a scan a pile grows from 12 to 20 in place; clicking it opens a drawer with the old 12 frames. If an earlier frame joined (anchor changed), merging onto it silently does nothing and a rename goes to a key no grouping has.
- **Fix (recommendation):** Have handlers look up the current grouping at event time (by `node.dataset.key`), or push the grouping into `touched` whenever it changes and wire the specific node rather than re-querying by key.
- **Verifier:** Confirmed; temporary until the next full render and no catalog data lost, so MED. The "keep is lost" claim is wrong (mid-scan renames take the name-only path). The querySelector-collision sub-claim is only an edge case.

**LIB-35 · The stack drawer never shows the undecodable badge: framePanel passes a filename, but the map is keyed by full canonical path** — correctness · CONFIRMED · found by X06, R02 (×2)
- **Where:** `ui/library.js:1685`; `:16-20` (stale comment), `:57-60`, `:369`; `crates/catalog/src/lib.rs:1384-1397`
- **What:** `framePanel` calls `decodeBadge(f.filename)`, which can never match the full-path keys, so drawer figures for unreadable files get no warning badge and no Reject/Recycle menu.
- **Scenario:** A pile holds an HDR DNG rawler can't read: the grid stack shows the warning, but inside the drawer, where culling happens, the frame shows only a placeholder.
- **Fix (recommendation):** Call `decodeBadge(f.path)` and fix the "lowercased FILENAME" comment.
- **Verifier:** Confirmed.

**LIB-36 · KEYMAP "next"/"prev" are never read, and "back" works only in the drawer, yet Settings lets the user rebind them; two docs still say there is no keymap UI** — refactor · CONFIRMED · found by R02, U07 (×2)
- **Where:** `ui/library.js:193` (also 182-188, 233-242, 2487-2494, 3250-3252); `ui/analysis.js:219-220`; `docs/app.md:210-212`; `ui/index.html:1352-1358`
- **What:** `keyAction()` is only consulted for pick/reject/unflag/edit/cover/back in the drawer and grid; arrows and Develop's Escape are hard-coded. The Settings keymap editor still offers Next, Previous and Back as rebindable.
- **Scenario:** Rebind "Next frame" to J: J does nothing anywhere and ArrowRight keeps working. Rebinding Back to Q closes the drawer but does not leave Develop.
- **Fix (recommendation):** Route next/prev/back through `keyAction()` (one dispatcher), or remove them from `KEYMAP_LABELS` until then. Fix the comment and docs/app.md.
- **Verifier:** Confirmed.

**LIB-37 · backToGrouping (the Stack link, Esc, mouse Back) cannot return to the stack: renderCollection clears openGrouping** — correctness · CONFIRMED · found by X06, R02 (×2)
- **Where:** `ui/library.js:3209` (3205-3210), `:416-421` (showLibrary), `:1448`, `:1789-1798` (removeLoupe), `:1786-1787` (comment); `ui/develop.js:1126`, `:1157`
- **What:** `backToGrouping` sets `openGrouping` then calls `showLibrary`, whose `renderCollection()` removes the drawer and clears `openGrouping`. Nothing re-expands the pile, so it behaves like `backToCollection`.
- **Scenario:** Cull in a drawer, double-click a frame, edit, press Esc or "Back to this stack": you land on the grid with the drawer closed and must find the pile again.
- **Fix (recommendation):** After rendering, re-expand the grouping by membership and restore focus to the frame just edited (or render with keepLoupe). Fix the comment at 1786-1787.
- **Verifier:** Confirmed; no DECISIONS entry records this as intended.
- Also covers LIB-53 (U07).

**LIB-40 · Revisiting a grouped collection reads its piles twice and rebuilds the whole grid three times, and the library_open render closes a drawer the user just opened** — sequencing · CONFIRMED · found by P06, P02 (×2)
- **Where:** `ui/library.js:814` (also 759-767, 859-865, 1007-1011, 1448); `app/src-tauri/src/library_cmds.rs:453-507`, `:600-609`, `:838-847`
- **What:** The grid is rendered from cache, then after `library_open`, then after the scan reply; for a complete collection that reply re-runs `read_piles`. The `library_open` render has no open-drawer guard and calls `removeLoupe()`.
- **Scenario:** Re-entering an 800-pile collection: three full grid builds (estimated 100-300 ms of window-thread JS each), thumbnails re-requested, and a drawer opened from the cached render during the seed closes itself when `library_open` returns.
- **Fix (recommendation):** One call returns piles plus a complete flag; render once, diff before re-rendering, and guard the `library_open` render like the scan path.
- **Verifier:** Confirmed; per-render cost is an estimate. Touches TODO #168. See also LIB-46.

**LIB-41 · collection_image_counts' doc claims a sync command on the blocking pool; (async) sync commands block tokio workers** — docs-drift · CONFIRMED · found by U16
- **Where:** `app/src-tauri/src/library_cmds.rs:1182` (1187-1190); also `:1440`, `:526`, `:1062`
- **What:** The doc says it is a sync command on Tauri's blocking pool; it is `#[tauri::command(async)]`, which in tauri-macros 2.6.3 runs a sync fn on a tokio worker. The same applies to `library_new_collection`, `library_scan` and `home_data`.
- **Scenario:** Moving 300 raws (about 13 GB copied and re-hashed) occupies a tokio worker for minutes; a builder trusting the comment believes heavy commands are on the blocking pool.
- **Fix (recommendation):** Fix the comment; move the long commands to `async fn` + `spawn_blocking`/`tasks::run_blocking`, as `library_quality` does.
- **Verifier:** Confirmed against tauri-macros wrapper.rs.

**LIB-43 · library_describe uses the folder name and ignores the catalog's display name and pinned cover** — correctness · CONFIRMED · found by U16
- **Where:** `app/src-tauri/src/library_cmds.rs:146`, `:129-137`; `crates/library/src/lib.rs:887-893`; `ui/library.js:405`, `:4016`; `ui/main.js:761`; `app/src-tauri/src/ingest_cmds.rs:76-86`
- **What:** `library_describe` calls `describe_folder`, which names the collection after its folder and passes no cover, unlike `describe_with_cover`. It is the entry point for restore-last-location, Home tiles and Import Open.
- **Scenario:** Rename an imported event "Zoo" to "Zoo with Mia". After a restart, or from a Home pile tile, the header says "Zoo"; from the Welcome collection tile it says "Zoo with Mia". Pinned covers are dropped on those paths.
- **Fix (recommendation):** Route through `describe_with_cover` with the registered name and cover, falling back to `describe_folder` for unregistered folders.
- **Verifier:** Confirmed.

**LIB-44 · Moved and recycled files keep their photo rows and entries, so collections show dead tiles for them** — correctness · CONFIRMED · found by U16
- **Where:** `app/src-tauri/src/library_cmds.rs:486` (469-477), `:1521`, `:1586`; `crates/catalog/src/lib.rs:2199-2211`
- **What:** `read_piles` builds tiles from catalog rows without checking files exist. "New collection" detaches moved files to loose entries rather than removing them; recycle only clears the decode error.
- **Scenario:** After moving 10 frames out of Safari, Safari still shows them as loose singles with no file. A recycled undecodable file stays in its pile as a broken tile.
- **Fix (recommendation):** When a file leaves a collection, delete its entry and re-key or delete its `photos` row in the same operation; optionally drop missing members at open using one directory listing.
- **Verifier:** Confirmed; no code deletes `photos` rows, and the post-move rescan shows the dead tiles immediately.

**LIB-46 · Opening a collection reads its piles twice, scans the whole photos table each time, and runs the undecodable scan twice** — sequencing · CONFIRMED · found by P04
- **Where:** `app/src-tauri/src/library_cmds.rs:838` (also 453-507, 511-518); `crates/catalog/src/lib.rs:1658-1671`, `:1386-1398`; `ui/library.js:802`, `:839-843`; `app/src-tauri/src/mutations/pile.rs:79`; `order.rs:48`
- **What:** `library_open` then `completed_grouping` both run `read_piles`. `images_of` and `decode_errors_under` use non-sargable `substr(lower(path))` full scans, while other queries already use the sargable range. The undecodable query runs at open and again 2.5 s later. Every pile edit reply also runs `read_piles`.
- **Scenario:** A grouped 4,000-frame collection in a 40k-row catalog: about 190 ms of catalog reads per open (synthetic measurement of parts), about 25 ms with ranges and a single read (estimated).
- **Fix (recommendation):** Range queries for `images_of` and `decode_errors_under` (with LIB-3's direct-child fix), have `library_open` report completeness, read `entered_files` once, and query decode errors once per open.
- **Verifier:** Mechanism holds; correction: for a grouped collection `read_piles` calls `entered_files` once, so the estimate is somewhat lower. Most of it runs off the window thread after first paint.

**LIB-47 · Any thumbnail failure is recorded as a permanent, path-keyed decode error, even transient I/O errors** — correctness · CONFIRMED · found by U13
- **Where:** `app/src-tauri/src/main.rs:1427` (1402-1409); `crates/catalog/src/lib.rs:1339-1354`
- **What:** Any error from `thumbnail_cached` on an existing file is stored with `set_decode_error`, keyed by path only (no mtime, size or decoder version), and never retried. `set_decode_error` also inserts a `photos` row for any path, including card files.
- **Scenario:** A sharing lock during a thumbnail request marks the raw undecodable for good. After a rawler upgrade that reads Lightroom HDR DNGs, the old failures stay 404. Card B's readable file at the same path as card A's failed one inherits the mark.
- **Fix (recommendation):** Record only decoder errors (typed error from `thumbnail_jpeg`), store mtime+size+decoder version with them and treat a mismatch as unknown; don't create rows outside registered collections.
- **Verifier:** Confirmed; scenario (a) needs an exclusive lock (uncommon), (b) and (c) follow directly. Card thumbnails going through thumb:// was not verified.

**LIB-48 · Moving frames to a new collection discards their analysis records (path-keyed): full re-decode and re-detection, and people tags vanish from search** — perf · CONFIRMED · found by U28
- **Where:** `crates/library/src/analysis.rs:157` (148-158); `app/src-tauri/src/library_cmds.rs:1505`, `:1527`; `crates/ingest/src/lib.rs:657`; `crates/library/src/tags.rs:79`
- **What:** Analysis records and the thumbnail cache are keyed by path+mtime+size. The move keeps mtime and size but changes the path, and nothing carries the records over.
- **Scenario:** Move 300 CR3s to a new collection: person tags stop matching them in search, and the first open redoes thumbnails (about 443 ms each, waited on) plus analysis (about 370 CPU-seconds, estimated).
- **Fix (recommendation):** Add `analysis::carry(from, to)` (and a thumb-cache equivalent) called after each successful `copy_verified`.
- **Verifier:** Confirmed; once per move in a less common flow.

**LIB-50 · Docs say shift-click splits a pile, edits are "reapplied on rescan, splits before merges", and drag uses a checkbox selection; none of these is how the Library works now** — docs-drift · CONFIRMED · found by R03
- **Where:** `docs/app.md:177` (175-180); `ARCHITECTURE.md:163`; `docs/SPEC.md:150`; `ui/library.js:1708`, `:1723`
- **What:** Shift-click is range selection, the checkbox was removed, there is no split gesture, and piles persist as `entries` rather than being replayed. "Splits before merges" describes import events.
- **Scenario:** A user or assistant told to shift-click to split extends a selection instead; a builder looks for a replay step that doesn't exist.
- **Fix (recommendation):** Document the current gestures (rubber-band, shift range, ctrl toggle, carve to stack, drag out to unpile), say piles are read on open, and move "splits before merges" to the Import section.
- **Verifier:** Confirmed.

**LIB-51 · library.md says the sharpness pass runs on index_pool; it runs on chore_pool, which exists so chores cannot hold up grouping** — docs-drift · CONFIRMED · found by R03
- **Where:** `docs/architecture/library.md:159` (159-161); `crates/library/src/lib.rs:332-338`, `:1203`, `:1230`, `:1514`
- **What:** The doc puts both heavy passes on `index_pool` and never mentions `chore_pool`, `wait_for_scans` or lowest-priority threads.
- **Scenario:** A builder adds a new per-frame chore to `index_pool` per the doc and reintroduces the "Grouping 0/N" stall `chore_pool` was built to stop.
- **Fix (recommendation):** Rewrite the paragraph to name both pools and say new chores belong on `chore_pool`.
- **Verifier:** Confirmed.

**LIB-52 · refreshLoupeAfterMove never updates openLoupeG, so the next ranking repaint puts the moved frames back in the drawer** — correctness · CONFIRMED · found by U07
- **Where:** `ui/library.js:1397` (1397-1404), `:1969`, `:2001-2007`, `:585`
- **What:** After a drag-out, `openGrouping` and `loupeFrames` are updated but `openLoupeG` keeps the old pile. `reorderOpenDrawer` rebuilds from it, and the refreshed panel renders in capture order rather than best-first. An undo does not refresh the open drawer either.
- **Scenario:** Open a 20-frame pile on a first visit, drag 3 frames out (drawer shows 17); when the sharpness pass lands, the 3 frames reappear in the drawer and in the selection set.
- **Fix (recommendation):** Keep one source of truth (set or derive `openLoupeG`), render ranked frames there, and rebuild the open drawer from `groupings` on `pile/changed`.
- **Verifier:** Confirmed; nothing is lost, but the drawer shows wrong membership.

**LIB-54 · Flag filter leaves hidden frames in the justified-row maths, so "Picks only" shows small, mismatched tiles** — correctness · CONFIRMED · found by U07
- **Where:** `ui/library.js:1930` (1930-1960), `:2184-2186`; `ui/index.html:863`
- **What:** `layoutDrawer` counts every figure, including `display:none` filtered ones, so visible tiles keep the full pile's row heights.
- **Scenario:** A 30-frame pile with 3 picks, "Picks only": the three show at the 30-frame size, with different heights, on one ragged line.
- **Fix (recommendation):** Exclude `.filtered-out` figures before computing rows.
- **Verifier:** Confirmed; the comment claiming the re-run removes the gaps is wrong.

**LIB-55 · Ranking repaint runs twice per pass and rebuilds the drawer and grid under an active drag, orphaning the frame-drag ghost** — correctness · CONFIRMED · found by U07
- **Where:** `ui/library.js:2004` (also 1577, 1984-1992, 2015, 2621-2717, 2727-2742); `app/src-tauri/src/library_cmds.rs:1248`
- **What:** The quality pass triggers `refreshRanking` twice (bus event before the reply, then the reply). Each run replaces the drawer panel's HTML with no check for a drag, and a frame drag has no window-level safety net.
- **Scenario:** On a first visit, start dragging a frame out as the pass finishes: the captured figure is detached, its finish never runs, and the `.frame-ghost` stays frozen on screen until reload.
- **Fix (recommendation):** Repaint once per pass; defer while any drag is live (set `pendingRegroup`); add a window `pointerup` net for frame drags.
- **Verifier:** Confirmed. Correction: the stale `.drop-target` does not last until reload (the next card rebuild drops it). Perf figure is an estimate.

**LIB-56 · Mid-scan, a drop from the drawer onto a stack whose draft key changed is silently discarded; the Edit key fails the same way** — correctness · CONFIRMED · found by U07
- **Where:** `ui/library.js:2691` (also 2669, 2707-2714, 2471-2473, 962-967)
- **What:** With the drawer open, partials replace `groupings` but leave grid cards stale. A drop resolves its target by the card's key, which may no longer exist; it then closes the drawer with no change and no message. `editFocused` looks up `openGrouping` the same way.
- **Scenario:** During a first-open scan, drag a frame from a drawer onto a nearby draft stack that a partial has re-anchored: the drawer closes and nothing moved. E/Enter after such a partial does nothing.
- **Fix (recommendation):** Resolve the drop target by membership (`n.__frames`) and report failures; have `editFocused` use `loupeFrames`/`openLoupeG`.
- **Verifier:** Confirmed by tracing.

**LIB-57 · A small drag inside the drawer carves the selected frames into a new pile and closes the drawer** — ux · CONFIRMED · found by U07
- **Where:** `ui/library.js:2701` (2701-2705), `:2651`, `:2619-2630`
- **What:** Any release more than 8 px from the start and not over a `.stack` counts as "dropped on empty space", and drawer figures are never inside a `.stack`.
- **Scenario:** Select 4 frames, press on one, move 10 px and release over a neighbour: the 4 frames become a new pile and the drawer closes.
- **Fix (recommendation):** Treat a release inside `.stack-loupe` as cancel; create a pile only over the grid's empty area or via a menu action.
- **Verifier:** Confirmed; undoable, so MED.

**LIB-58 · Name-to-keep re-implements pileUpdate but skips the scan pause, the mid-scan reconcile and the stale-collection check** — sequencing · CONFIRMED · found by U08
- **Where:** `ui/library.js:2981` (also 3048-3053, 605-617, 532-556, 713); `app/src-tauri/src/mutations/pile.rs:166-182`
- **What:** Both rename paths assign `groupings = await pileRequest(...)` directly, with no pause, no `reconcileMidScan` and no collection check; naming a draft also takes two recorded requests.
- **Scenario:** Name a draft during a re-scan: streamed clusters vanish until the next partial. One Ctrl+Z undoes the keep but not the name. Switching collection mid-request files A's piles under B's cache.
- **Fix (recommendation):** Use `pileUpdate` (or a shared helper) for the promote step with a captured-path check; better, one `pile/name` request with `keep:true` and one history entry.
- **Verifier:** Confirmed; also, `pile/name` publishes `pile/changed` while the request isn't counted as in flight, so the reload listener races the assignment.

**LIB-60 · During an incremental scan the partials replace the grid's data with only the new photos, so existing piles become unmergeable and vanish on re-render** — correctness · CONFIRMED · found by S03
- **Where:** `ui/library.js:962` (also 625-626, 1311-1320, 2691-2692); `app/src-tauri/src/library_cmds.rs:714-735`; `crates/library/src/lib.rs:479-494`
- **What:** Partials cluster only unentered photos, and the UI replaces `groupings` and the cache with them. Old DOM nodes stay visible but every lookup through `groupings` misses them.
- **Scenario:** 300 new raws land in a collection with 120 stored piles. Dragging a new stack onto an old pile does nothing; closing a drawer re-renders and the 120 old piles disappear until the scan finishes; re-entering mid-scan shows only new photos.
- **Fix (recommendation):** Send stored piles plus partial clusters, or merge the partial into the current `groupings` in the UI.
- **Verifier:** Confirmed; transient, the final `read_piles` corrects it. See also LIB-31.

**LIB-61 · The thumbnail &v= version is the capture time, not the mtime: it never changes when the file does, and it flips between partial and final renders** — correctness · CONFIRMED · found by S14
- **Where:** `ui/main.js:76` (55-57); `app/src-tauri/src/library_cmds.rs:391-401`; `crates/catalog/src/lib.rs:877-882`; `crates/library/src/lib.rs:619-628`; `ui/library.js:997`, `:1439-1442`; `ui/develop.js:1135`
- **What:** Stored frames carry the EXIF capture time (and a lowercased path) as `epoch`; scan partials carry mtime and keep-case paths. The UI uses `epoch` as the immutable-cache buster and documents it as mtime. The Info card's "Captured" also depends on which source a frame came from.
- **Scenario:** Edit a JPEG in Photoshop: the grid keeps the old thumbnail for the session, so CODE-REVIEW-FINDINGS #19 is not fixed for the grid. A first scan's partial and final renders use different URLs for the same photo, re-requesting visible tiles.
- **Fix (recommendation):** Give Frame separate `mtime` (versioning) and `captured_at` (display/order) fields, build `path` the same way in both constructors, and fix the comments.
- **Verifier:** (a) confirmed; (b) overstated for incremental scans (partials hold only new frames), confirmed for first scans. Related to CODE-REVIEW-FINDINGS #19, which only covers the Welcome residue; this gap is new.
- Also covers LIB-63 (P-C3): adds the path-case mismatch and the "Captured" row shifting by the mtime drift.

**LIB-62 · OneDrive Files-On-Demand: opening a collection downloads every photo** — resource · CONFIRMED · found by P-C2
- **Where:** `crates/library/src/lib.rs:281`, `:566-590`; `app/src-tauri/src/ingest_cmds.rs:353-365`; `app/src-tauri/src/library_cmds.rs:1269-1277`
- **What:** Nothing checks `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`/`OFFLINE`. The scan, EXIF pass and chores read every file, which hydrates online-only placeholders.
- **Scenario:** A library under a OneDrive-backed Pictures folder with 1,000 online-only CR3s: opening it queues about 30-50 GB of downloads (estimated) and fills the system disk.
- **Fix (recommendation):** Read file attributes; skip background chores for cloud-only files and fingerprint them only on view, or ask once per collection.
- **Verifier:** Confirmed; depends on where the library root is (JW's is on E:).

**LIB-65 · Pointing Storylight at an existing photo library registers nothing; "Add collection" adds one folder, not its subfolders** — ux · CONFIRMED · found by P-C6
- **Where:** `app/src-tauri/src/library_cmds.rs:1411` (1411-1425); `crates/catalog/src/lib.rs:2759-2773`, `:2795`; `ui/main.js:1195-1204`; `ui/library.js:436-439`
- **What:** Setting a library root only stores the string, and Add collection registers exactly one folder. The recursive walker exists but only runs on corruption rebuild.
- **Scenario:** First run with the root at `E:\Photography` (200 shoot folders): Welcome and Library are empty; adding `E:\Photography` registers one collection with 0 photos.
- **Fix (recommendation):** Offer to run `register_media_dirs` when the root is set or via "Add folder (include subfolders)", as a background chore announcing the count.
- **Verifier:** Confirmed; a UX gap rather than a code bug.

**LIB-66 · Restoring the last Library location enters a collection whose folder is gone and shows stored piles with dead thumbnails and no message** — correctness · CONFIRMED · found by P-C6
- **Where:** `ui/library.js:406` (381-383 comment, 435, 873-883); `app/src-tauri/src/library_cmds.rs:141-149`, `:512-518`; `crates/library/src/lib.rs:474-476`
- **What:** `restoreLocationOnce` checks only `c.path`, not `c.present`, so a missing folder is entered; `library_open` paints stored piles; the scan error is only logged. The comment says a missing folder should land at the root.
- **Scenario:** Last in a collection on E:, quit, unplug E:, open Library: the grid appears with 404 thumbnails, live buttons, and no "drive not connected" message.
- **Fix (recommendation):** Return false when `!c.present` (as Import Open does); show a "drive not connected" empty state for missing folders. (renderLibraryRoot's missing error handling is LIB-131.)
- **Verifier:** Confirmed; the slow-share repaint race is still a hypothesis.

**LIB-68 · Grid rename has no "settled" guard: Esc does not cancel, Enter commits twice, a scan partial commits half-typed text** — correctness · PLAUSIBLE · found by U08, X06 (×2)
- **Where:** `ui/library.js:2971` (2962-3003); compare `:3037-3040` (beginLoupeRename's guard); `ui/main.js:817-838`
- **What:** If WebView2 fires blur when the focused input is removed (untested), Esc's synchronous re-render would trigger `commit(true)` and save the typed name, and Enter could commit twice. The non-promote branch also awaits with no catch, so a failure leaves the input on screen.
- **Scenario:** Likely: type "Beach" on a draft's label and press Esc; the name may be saved and the draft promoted to kept. The partial-rewrites-input case only arises when a card's innerHTML is rebuilt.
- **Fix (recommendation):** Copy the `settled` guard, skip requests when the name is unchanged, wrap both branches in try/catch with a visible error, and optionally hold partials while a rename input is open.
- **Verifier:** Code shape confirmed; the blur-on-removal behaviour is untested. The missing catch is confirmed. The import-event rename has the same shape.

**LIB-69 · recycle(): pFrom passed through unnormalised (forward slashes, more than 260 chars), so SHFileOperationW may refuse it** — error-handling · PLAUSIBLE · found by P-C4
- **Where:** `app/src-tauri/src/library_cmds.rs:1602`; `ui/library.js:100`, `:142`
- **What:** The UI sends the forward-slash frame path straight to `SHFileOperationW`, which expects native fully qualified paths and has no long-path support. If it rejects `/` separators, every recycle may fail.
- **Scenario:** Likely: Recycle on `c:/users/jw/pictures/…/img_0001.cr3` returns "shell error 124" although the file exists.
- **Fix (recommendation):** Canonicalise and convert to backslashes (strip `\\?\` under MAX_PATH), or move to `IFileOperation` (which also fixes LIB-18). Test on one real path.
- **Verifier:** Untested; if it holds, the recycle feature is broken.

### LOW

**LIB-70 · Dead pile and ingest commands still registered: library_new_pile and library_dissolve_pile bypass history and re-scan; ingest_unmerge has no caller** — refactor · CONFIRMED · found by S08, R05, P04, R04, U16, R01, U10 (×7)
- **Where:** `app/src-tauri/src/library_cmds.rs:1367` (also 1392-1407); `app/src-tauri/src/ingest_cmds.rs:104`; `app/src-tauri/src/main.rs:1713`, `:1740-1741`; `crates/catalog/src/lib.rs:2151-2178`, `:2214-2240`, `:2303`, `:1628`; `docs/design/messaging.md:98`
- **What:** No UI or MCP code calls these. The pile commands write piles with no history, publish retired announcements, and run a full synchronous re-cluster.
- **Scenario:** A future change wires "new pile" to the registered `library_new_pile`: an un-undoable edit with no `pile/changed`, blocking on a full re-scan (and, per LIB-4, dissolving drafts).
- **Fix (recommendation):** Delete the three commands and their registrations, as was done for merge/split.
- **Verifier:** Confirmed by search; maintainability only.
- Also covers LIB-141 (P-C3): additionally, `open_preview` is registered and dormant but pipeline.md:28-33 and shell.md:67 describe it as live; mark it dormant or unregister it.

**LIB-71 · Legacy grouping merges/splits are re-read every partial tick, and the split filter can never match** — refactor · CONFIRMED · found by R05, R01, R03, U16, U10 (×5)
- **Where:** `app/src-tauri/src/library_cmds.rs:197` (183-221, 729); `crates/library/src/lib.rs:760-762`, `:766-815`; `crates/catalog/src/lib.rs:2264-2276`; `crates/catalog/src/migrate.rs:109-131`; `app/src-tauri/src/mutations/name.rs:19`
- **What:** Nothing writes grouping-scope merges/splits any more; only migrated rows exist, yet both tables are read every tick. Split keys are `dir|file` but the filter tests `dir/`, so splits never apply, and Reset never clears them.
- **Scenario:** A migrated merge set is re-applied to fresh clusters on every scan and partial, even after Reset; a migrated split is silently ignored.
- **Fix (recommendation):** Drop merges/splits from Decoration and `apply_stored`, delete the legacy rows in a migration, and share one SCOPE constant.
- **Verifier:** Confirmed. Acknowledged as "being superseded" in library.md:63-65; no TODO.
- Also covers LIB-101 (U18): the `|` vs `/` mismatch, introduced by commit 83877f2; `grouping_key` also lowercases without canonicalising slashes.

**LIB-72 · Collection cover is the earliest-modified frame, but the comment promises the frame a third of the way in** — correctness · CONFIRMED · found by U18, S01, S14 (×3)
- **Where:** `crates/library/src/lib.rs:130` (130-134; fn doc 104-105); `ui/library.js:447`
- **What:** The inline comment says "a third of the way in, past the throwaway first shots"; the code keeps the smallest mtime. The fn doc ("earliest-modified") matches the code.
- **Scenario:** A shoot that starts with a lens-cap or grey-card frame shows that frame as its unpinned Library cover.
- **Fix (recommendation):** JW to choose (taste call): pick index count/3, or delete the comment.
- **Verifier:** Confirmed; downgraded to LOW since the public doc is accurate.
- Also covers LIB-151 (P-C6), whose second half (collection_image_counts' "sync" doc) is LIB-41.

**LIB-73 · Grouping.is_pile now means "kept" (not draft); rename to kept** — naming-drift · CONFIRMED · found by R05, R01, U08 (×3)
- **Where:** `crates/library/src/lib.rs:53` (53-56); `app/src-tauri/src/library_cmds.rs:257`, `:479`; `ui/library.js:2073`, `:2974`, `:3044`
- **What:** `read_piles` passes `!p.draft` as `is_pile` and the UI uses it as "kept", but the field doc says "a user-made manual pile". Import-made piles also come back `true`.
- **Scenario:** A builder reads `is_pile == false` as "not a pile" and treats a 40-frame draft as a loose single.
- **Fix (recommendation):** Rename to `kept` across Rust and the three UI sites and rewrite the doc.
- **Verifier:** Confirmed; library.md:64 is already accurate.

**LIB-74 · mountCompactHeader adds a window resize listener on every collection render and never removes it** — resource · CONFIRMED · found by U08, X06, X07 (×3)
- **Where:** `ui/library.js:2945` (2916-2921, called at 1539)
- **What:** Each render adds a new `resize` listener whose closure keeps the detached bar alive.
- **Scenario:** A long scan re-renders about once a second; after 10 minutes there are about 500 listeners and detached bars, and each resize runs all of them.
- **Fix (recommendation):** Keep the handler in a module variable and remove it before adding, or register once and read the current bar.
- **Verifier:** Confirmed; a slow leak.

**LIB-75 · Each Welcome visit rebuilds the whole grid 4-5 times, and the first paint can use placeholder tile sizes** — sequencing · CONFIRMED · found by P02, P06, U08 (×3)
- **Where:** `ui/library.js:3452` (3457-3489, 3711-3741, 3836-3866, 3972-3981); `app/src-tauri/src/library_cmds.rs:1187-1203`
- **What:** `showHome` renders from cache and again on each of three replies and the validation batch; each replaces the grid, restarting slideshows and re-probing orientation.
- **Scenario:** About 4-5 rebuilds per visit (well under 100 ms in total); the medium-size-tiles-then-jump case is a first-visit hypothesis.
- **Fix (recommendation):** Await the three requests together for one fresh render, and cache counts until collections change.
- **Verifier:** Mechanism confirmed; downgraded to LOW. The tile-size jump remains a hypothesis.

**LIB-76 · sample_frames divides by k instead of k-1, so small folders sample only their first half** — correctness · CONFIRMED · found by U16, S02 (×2)
- **Where:** `app/src-tauri/src/library_cmds.rs:1052` (1051-1052), `:1131-1132` (pile sample), `:106`; `ui/library.js:3890`, `:3511-3513`
- **What:** `i*(n-1)/k` collapses small sets and never reaches the last frame; the pile sample uses a fixed `/3`, dropping frames for piles of 2-3.
- **Scenario:** A 10-photo collection samples files 0-4 only; a 1,000-frame shoot's slideshow covers the first quarter; a 2-frame pile shows one sheet and no scrub.
- **Fix (recommendation):** Divide by `count-1` (with count ≤ 1 meaning the middle frame) in both places; return the slideshow spread separately from the filler pool.
- **Verifier:** Confirmed; `scene_samples` already uses the right divisor.
- Also covers LIB-149 (P-C6).

**LIB-78 · Pass-1 clustering recomputes the run centroid from scratch for every frame (O(L^2) per run)** — perf · CONFIRMED · found by U18, S03 (×2)
- **Where:** `crates/library/src/lib.rs:655` (centroid 228-246, cluster 430-433); `app/src-tauri/src/library_cmds.rs:688-741`
- **What:** Each frame recomputes the whole run's centroid, and the full clustering re-runs on every partial tick, on a normal-priority ticker thread.
- **Scenario:** Typical runs cost microseconds; a 3,000-frame same-scene run costs roughly 0.3-1 s per cluster call, repeated every tick (estimated).
- **Fix (recommendation):** Keep running sums and bit counts per run; lower the ticker's priority or cluster on the chore pool.
- **Verifier:** Confirmed; background only.
- Also covers LIB-145 (P-C6): adds the normal-priority ticker and that a folder of all-failed decodes forms one huge identical run.

**LIB-79 · "loupe" names the pile drawer in the code, while #162's loupe is the MCP get_crop magnifier** — naming-drift · CONFIRMED · found by R02, U07 (×2)
- **Where:** `ui/library.js:1782` (180, 1789-1826, 1833, 1855, 1969, 3008); `ui/index.html:991-1018`; `README.md:106-107`; `docs/DECISIONS-TO-REVIEW.md:180`
- **What:** Docs call it the drawer, the code calls it the loupe, and "loupe" now also means the get_crop magnifier.
- **Scenario:** A builder asked to work on "the loupe" cannot tell which is meant. U07 also notes the header's "N piles" counts single photos.
- **Fix (recommendation):** Rename to drawer (`.pile-drawer`, `closeDrawer`, `drawerFrames`, `openDrawerPile`…), migrate the localStorage key, update the README glossary.
- **Verifier:** Confirmed; naming only.

**LIB-80 · "Clear selection" closes the open drawer and rebuilds the whole grid** — ux · CONFIRMED · found by U07, P02 (×2)
- **Where:** `ui/library.js:2604`, `:1448`, `:3092-3100`
- **What:** The frame menu's Clear calls `renderCollection()` without keepLoupe, removing the drawer; the merge bar's Cancel also rebuilds the grid just to drop classes.
- **Scenario:** Select 3 frames in a drawer, right-click → Clear selection: the drawer disappears and the grid is rebuilt.
- **Fix (recommendation):** Clear the selection in place (`paintFrameSelection`, class toggles).
- **Verifier:** Confirmed; perf figure not measured.

**LIB-81 · Rubber-band selection, drawer resize and the drawer fly-out run synchronous layout on every pointer move** — main-thread · CONFIRMED · found by P02, U08 (×2)
- **Where:** `ui/library.js:3402` (3416-3431, 3372-3377), `:1867-1871`, `:2098-2118`, `:3073-3091`, `:1772-1780`
- **What:** Each pointer move writes a style, reads every tile's rect, toggles every tile, rebuilds the merge bar, and in the drawer runs the grid-wide flag filter; resize calls `layoutDrawer` synchronously.
- **Scenario:** Marquee across 1,300 cards or resizing a 300-frame drawer: estimated 3-10 ms per move.
- **Fix (recommendation):** Cache rects at pointerdown, diff the selection, update the bar on count change, use `scheduleDrawerLayout`, batch reads before writes.
- **Verifier:** Mechanism confirmed; timings not measured.

**LIB-83 · library_new_collection doc and guards drift: no ledger exists, the "inside the source" guard is missing, and folders are dated by mtime** — docs-drift · CONFIRMED · found by U16
- **Where:** `app/src-tauri/src/library_cmds.rs:1437`, `:1477-1493`, `:1501`, `:1508-1513`, `:1544-1548`
- **What:** Step 3 says "SAVE the ledger" (none exists). The guard comment promises a "sitting inside the source" check the code doesn't make. The destination date comes from mtimes though catalog capture times exist. An abort leaves the created folder tree.
- **Scenario:** Frames from a copied folder land under this year rather than the shoot's year; an aborted move leaves an empty `2026/Name` folder.
- **Fix (recommendation):** Update the doc, implement or drop the inside-source claim, date from catalog capture times with mtime fallback, and remove an empty created folder on abort.
- **Verifier:** Confirmed; library.md:149-152 also omits the pile detach.
- Also covers LIB-139 (P-C2): the `canonicalize` equality compares a `\\?\` path with a raw one, so it never decides anything; the non-empty check does the work.

**LIB-84 · thumb:// treats an empty decode_error (the recycle "forget") as known-bad, so a restored file is never re-probed** — correctness · CONFIRMED · found by U13
- **Where:** `app/src-tauri/src/main.rs:1406`; `app/src-tauri/src/library_cmds.rs:1585`; `crates/catalog/src/lib.rs:1357-1371`
- **What:** Recycle sets `decode_error` to `""`; `decode_error()` returns `Some("")`, and thumb_response 404s on any `Some`.
- **Scenario:** Recycle an unreadable DNG, restore it from the bin (or upgrade rawler): it never gets a thumbnail, and loses its badge too.
- **Fix (recommendation):** Set NULL on recycle, or treat empty as none in `decode_error()`/thumb_response.
- **Verifier:** Confirmed; contradicts the "re-probed" comment.

**LIB-85 · cover::key lowercases a path inline with Unicode to_lowercase, against the pathkey rule** — style · CONFIRMED · found by U27
- **Where:** `app/src-tauri/src/mutations/cover.rs:19`; `order.rs:23`; `crates/ingest/src/pathkey.rs:27`
- **What:** Hand-rolled Unicode lowercasing disagrees with SQLite's ASCII NOCASE used by `cover_of`/`set_cover`.
- **Scenario:** `E:/Übung` vs `E:/übung` share a conflict key but not a cover row; an undo reports a spurious "changed since".
- **Fix (recommendation):** `format!("cover:{}", pathkey::canon(collection))`.
- **Verifier:** Confirmed; unlikely on NTFS.

**LIB-86 · Reset silently ignores malformed grouping params and re-clusters with defaults** — error-handling · CONFIRMED · found by U27
- **Where:** `app/src-tauri/src/mutations/mod.rs:78`; `ui/library.js:1497`
- **What:** `.ok()` turns a deserialize error into None, and `scan_now` uses defaults without logging.
- **Scenario:** A renamed or mistyped params field makes Reset cluster at the default distance with nothing in the log.
- **Fix (recommendation):** Return the serde error, or at least warn.
- **Verifier:** Confirmed.

**LIB-87 · The "grouping" names scope is defined twice, and reset uses name::SCOPE as its merges/splits scope** — naming-drift · CONFIRMED · found by U27
- **Where:** `app/src-tauri/src/mutations/name.rs:19`; `app/src-tauri/src/library_cmds.rs:12`; `mutations/pile.rs:103`
- **What:** Two copies of the constant; Reset passes the names constant to clear merges/splits.
- **Scenario:** Changing one constant silently splits renames from the decorated scope, or stops Reset clearing legacy rows.
- **Fix (recommendation):** One public constant used in all three places.
- **Verifier:** Confirmed; drift risk only.

**LIB-88 · "Load pass" naming no longer matches: captured_at written there is the scan's mtime, not EXIF** — naming-drift · CONFIRMED · found by U09
- **Where:** `crates/catalog/src/lib.rs:89` (89-90, 184-188, 859, 1655); `crates/library/src/lib.rs:519-557`; `app/src-tauri/src/library_cmds.rs:369-376`
- **What:** Docs describe a Load pass that reads EXIF; the only writer passes the scan's mtime, and the real EXIF-reading `load_captures` has no callers.
- **Scenario:** A builder uses `captured_at` as EXIF time for photos the EXIF pass hasn't reached; it is the file mtime.
- **Fix (recommendation):** Rename (e.g. `record_scan_time`), fix the three doc comments, delete `load_captures`.
- **Verifier:** Confirmed; `load_image`'s own doc is accurate.

**LIB-89 · Photos loosened from a pile can tie in position: loosen_pile assumes gaps that set_members and detach do not maintain** — correctness · CONFIRMED · found by U10
- **Where:** `crates/catalog/src/lib.rs:2952` (2949-2952), `:2899-2904`, `:2203-2208`
- **What:** `loosen_pile` assumes `ORDER_GAP` spacing, but leaving and detached members get the pile's own position.
- **Scenario:** Removing a photo from a pile ties it with the pile; ties are broken by start time, so the user's manual order is lost.
- **Fix (recommendation):** Renumber after loosen/detach, or spread within the real gap; fix the comment.
- **Verifier:** Confirmed; the finding's worked example is off, but the tie happens directly. Ties are deterministic, not arbitrary.

**LIB-90 · An empty pile can be created or kept: update_pile accepts Some([])** — correctness · CONFIRMED · found by U09
- **Where:** `crates/catalog/src/lib.rs:576` (576-595, 855-857); `app/src-tauri/src/mutations/pile.rs:72-75`
- **What:** An empty member list empties the pile and then spares it from deletion; create inserts an empty pile. Only the MCP tool guards.
- **Scenario:** A `pile/update` with `images: []` leaves a zero-member kept pile that Home shows as empty.
- **Fix (recommendation):** Treat empty as delete for an existing pile and refuse on create, inside `update_pile`.
- **Verifier:** Confirmed; current UI callers send non-empty lists.

**LIB-91 · Pile undo does not record positions, so undone photos and piles move in a reordered collection** — correctness · CONFIRMED · found by S09
- **Where:** `crates/catalog/src/lib.rs:816`, `:2879-2920`, `:2953-2973`; `app/src-tauri/src/mutations/pile.rs:39-52`
- **What:** `PileEdit` stores membership, names and draft flags but not positions; undo rebuilds positions from hints.
- **Scenario:** Stack loose L1 (pos 1024) and L2 (pos 5120), then Ctrl+Z: L2 lands at 1025, jumping places. Undoing a merge ties the two piles' positions.
- **Fix (recommendation):** Record positions before/after in `PileEdit` and restore them.
- **Verifier:** Confirmed.

**LIB-92 · update_pile_images test doesn't prove dropped frames become loose rather than ungrouped** — test-gap · CONFIRMED · found by U35
- **Where:** `crates/catalog/tests/piles.rs:68` (1-3); `docs/architecture/data.md:82-87`
- **What:** The test only asserts the frames are in no pile; "loose" and "no entry" differ, and only loose matches the user's intent.
- **Scenario:** A regression that deletes leaving entries still passes, and the next scan re-piles frames the user deliberately dropped.
- **Fix (recommendation):** Assert the frames appear in `positions_of(coll)` or `entered_files`.
- **Verifier:** Confirmed.

**LIB-93 · Thumbnails and embedded previews ignore EXIF orientations 2, 4, 5 and 7, while the stored dimensions and the GPU path honour them** — correctness · CONFIRMED · found by X03
- **Where:** `crates/ingest/src/lib.rs:442` (442-447), `:550-558`; `crates/ingest/src/capture.rs:216`; `crates/pipeline/src/lib.rs:117-140`
- **What:** Thumbnails and previews apply only 3, 6 and 8; stored dimensions swap for 5-8 and Develop applies all eight.
- **Scenario:** An orientation-7 file: portrait tile with a landscape thumbnail; Develop preview flips when the render lands; loupe crop coordinates point at the wrong frame.
- **Fix (recommendation):** Apply the full dihedral mapping shared with the pipeline, or image 0.25's `apply_orientation`.
- **Verifier:** Confirmed; camera raws rarely use these orientations. The "deliberate" comment is not in DECISIONS.

**LIB-94 · lib.rs is a 1500-line grab bag that has outgrown the crate doc ("reading a collection and grouping its frames")** — refactor · CONFIRMED · found by U18
- **Where:** `crates/library/src/lib.rs:1` (also 317-410, 895, 1027, 1239, 1298, 1494)
- **What:** Pools and scan gating, sharpness, stats, tags, issues, rank and collection quality all live in the grouping crate root; `analysis.rs` reaches back into crate-private helpers.
- **Scenario:** Changing quality means editing between grouping helpers, bypassing the analysis/rubric module boundary.
- **Fix (recommendation):** Split into `measure`, `quality` and `pools` modules and update the crate doc.
- **Verifier:** Confirmed; maintainability only.

**LIB-95 · image_stats_under and library_image_stats say "below-normal index pool"; the code uses the lowest-priority chore pool and now also detects people** — docs-drift · CONFIRMED · found by S13
- **Where:** `crates/library/src/lib.rs:1183` (1203-1208); `app/src-tauri/src/library_cmds.rs:1315-1319`
- **What:** Docs name the wrong pool and describe only "coarse develop state"; the pass also runs blown-highlight and subject detection.
- **Scenario:** Someone tuning pools or wondering why tags arrive late is pointed at the wrong pool.
- **Fix (recommendation):** Correct both docs; either document subjects or drop them from this pass's `Want`.
- **Verifier:** Confirmed.

**LIB-96 · Vestigial *_progress variants and eight copies of "list media files in a folder"** — refactor · CONFIRMED · found by R01
- **Where:** `crates/library/src/lib.rs:1500` (300-301, 1494-1495, 1187-1228, 106-120); `app/src-tauri/src/library_cmds.rs:838`, `:851`, `:864`, `:952`, `:960`, `:1037`, `:1218-1232`
- **What:** The `_progress` variants are only called with throwaway counters, so the quality task is registered with `total: 0`. The media-listing logic is copied in about ten places with slightly different filters.
- **Scenario:** A multi-minute quality pass shows no progress; adding video means ten edits, and missing one makes counts disagree.
- **Fix (recommendation):** Wire the quality counter into a `tasks::Active` with a real total; one `media_files_in(dir)` helper used everywhere.
- **Verifier:** Confirmed. CODE-REVIEW-FINDINGS #33 covers only the predicate.

**LIB-97 · History narrated in comments (comment rule)** — comment-rule · CONFIRMED · found by U18
- **Where:** `crates/library/src/lib.rs:310` (also 95-97, 163-164, 211-212, 261-263, 1306-1310)
- **What:** Comments tell incident and tuning history (index_pool starvation date, "five copies (#33)", rank-weight tuning).
- **Scenario:** Mismatch with JW's rule that comments describe current behaviour; history belongs in commits.
- **Fix (recommendation):** Keep the present-tense reason, move the history to commit messages or DECISIONS.
- **Verifier:** Confirmed; the rule is JW's standing instruction, not in CONTRIBUTING.md or STYLE.md. 261-263 is borderline.

**LIB-98 · In-memory "grouping" names outlived the pile model; only catalog scope strings need the legacy word** — naming-drift · CONFIRMED · found by R03
- **Where:** `crates/library/src/lib.rs:40`, `:760`, `:766`; `ui/library.js:1`, `:10`, `:3205`; `app/src-tauri/src/library_cmds.rs:12`; `docs/architecture/data.md:19`
- **What:** The "kept for compatibility" note only justifies the catalog scope string, not in-process names like `Grouping`, `openGrouping`, `backToGrouping`.
- **Scenario:** Searching for "pile" misses the code that builds what users call piles.
- **Fix (recommendation):** Rename in-memory types/functions to pile terms; narrow the README/ARCHITECTURE note; fix data.md:19.
- **Verifier:** Confirmed.

**LIB-99 · Dead code and vestigial parameters in lib.rs** — refactor · CONFIRMED · found by U18
- **Where:** `crates/library/src/lib.rs:532` (519-557), `:1023`, `:739`, `:798`, `:100-102`, `:36`
- **What:** `load_captures`/`LoadedCapture` and `sharpness()` have no callers; `build_grouping`'s u64 is always 0; a split check is always true; `Frame.phash` is never read and empty for stored frames.
- **Scenario:** Public API with no users and a constant parameter threaded through every caller; `load_captures`' un-lowercased skip would be a bug if revived.
- **Fix (recommendation):** Delete the dead items, take `Vec<Frame>`, collapse the `_progress` pairs, drop or populate `phash`.
- **Verifier:** Confirmed.

**LIB-102 · Frame order tie-break differs between helpers, so the same frames can get a different anchor and key** — correctness · CONFIRMED · found by U18
- **Where:** `crates/library/src/lib.rs:848`, `:638`, `:708`, `:731`, `:778`
- **What:** Some builders sort by (epoch, filename), others by epoch only; mtime has whole-second ties in bursts, and the anchor determines the key and scatter.
- **Scenario:** Two burst frames share a second: the scan result and the next open pick different anchors, so key, name lookup and scatter differ.
- **Fix (recommendation):** One shared `sort_frames` (epoch, then filename), or sort inside `build_grouping`.
- **Verifier:** Confirmed; the per-group sort in `cluster_items` is actually safe.

**LIB-103 · extract_pile comment says a carved remainder becomes unnamed; the code keeps the name** — correctness · CONFIRMED · found by U18
- **Where:** `crates/library/src/lib.rs:839` (comment 834-836)
- **What:** The remainder always keeps the name, even after its anchor frame was pulled out.
- **Scenario:** Pull the first two frames out of "Cake": the remainder still reads "Cake".
- **Fix (recommendation):** Decide which is wanted (e.g. keep only when `r.key == g.key`) and make code and comment agree.
- **Verifier:** Confirmed.

**LIB-104 · Field and helper names no longer match what they do (max_distance, phash, priority helpers, analyze/analyse)** — naming-drift · CONFIRMED · found by U18
- **Where:** `crates/library/src/lib.rs:84` (also 35-36, 383, 398, 1052, 1221); `app/src-tauri/src/library_cmds.rs:1225-1229`
- **What:** `max_distance` is documented as dhash Hamming distance but bounds a combined distance; `phash` holds a dhash; `lower_`/`lowest_` priority helpers differ by two letters; mixed spellings; the "sharpness" task runs the whole quality pass.
- **Scenario:** Tuning `max_distance` on the wrong scale; logs saying "sharpness pass" for ONNX detection time.
- **Fix (recommendation):** Re-document and rename (`dhash`, `below_normal_priority`/`lowest_priority`, one spelling, task "quality").
- **Verifier:** Confirmed; maintainability only.

**LIB-105 · In-place count update leaves a singleton's badge and label, and the header pile count includes collapsing nodes** — correctness · CONFIRMED · found by U06
- **Where:** `ui/library.js:1243` (1247-1249), `:1340-1341`, `:1455`
- **What:** A pile shrinking to one frame keeps its "1" badge and "1 image" label; the header counts nodes still animating out via a positional selector.
- **Scenario:** A re-cluster splits a 2-frame pile: one card shows "1 image · 1 photo"; the header reads 57 piles when 54 exist.
- **Fix (recommendation):** Return false for count ≤ 1 with a badge, count only non-collapsing nodes, use an id for the span, use `plural()`.
- **Verifier:** Confirmed; transient.

**LIB-106 · Decode-menu Recycle leaves the frame in the grid as a "?" card; Reject repaints twice; uses openCollection to decide which view to refresh** — correctness · CONFIRMED · found by U06
- **Where:** `ui/library.js:145` (120-123), `:2330-2341`
- **What:** After recycling, `groupings` still holds the frame, so it re-renders as a badge-less broken card. Reject re-renders after `flag/changed` already did. View choice uses `openCollection`, not the active view.
- **Scenario:** Recycle a broken DNG from its badge: the tile stays as an unexplained "?". From a Home tile with a collection open, the hidden Library grid is re-rendered instead of Home.
- **Fix (recommendation):** Drop the frame from `groupings` (or reload read-only), remove the extra render, pick by active view.
- **Verifier:** Confirmed; no UI subscribes to `file/recycled`.

**LIB-107 · Leaving a scanning collection for the Library root makes every streamed partial throw in renderCollection** — error-handling · CONFIRMED · found by X06
- **Where:** `ui/library.js:1451` (423-429, 957-982, 1255-1259, 163-166, 860-861)
- **What:** `renderLibraryRoot` nulls `openCollection` but leaves `scanGen`/`scanActive`; later partials reach `renderCollection`, which throws on `c.name`, and overwrite global `groupings`.
- **Scenario:** Open a large import, click the Library crumb: an error line in the log about every second for the rest of the scan, which can hide real errors.
- **Fix (recommendation):** Bump `scanGen` or clear `scanActive` in `renderLibraryRoot`; return early when `openCollection` is null.
- **Verifier:** Confirmed; the throw happens before any DOM write, so only log noise.
- Also covers LIB-130 (U06): `scanActive` stays true at the root, so root scrolling sets `userScrolled`.

**LIB-108 · Undecodable map: comments contradict the keys and scope; the change check compares only counts; re-entry skips the reload** — comment-rule · CONFIRMED · found by U06
- **Where:** `ui/library.js:16` (72-73, 154-166, 774-785, 3461-3463); `app/src-tauri/src/library_cmds.rs:1554-1557`
- **What:** The comment says filename keys and per-collection scope; the map is full-path keyed and Home loads the whole catalog into it. `refreshUndecodable` compares counts only. The re-entry branch never reloads.
- **Scenario:** Re-enter a scanning collection after visiting the root: no ⚠ badges. A file fixed while another fails in the same window keeps a stale badge.
- **Fix (recommendation):** Fix the comment, compare key sets, refresh in the re-entry branch. (The drawer's filename lookup is LIB-35.)
- **Verifier:** Confirmed.

**LIB-109 · Wiring each grid card runs a document-wide querySelector by data-key, which is O(N^2)** — perf · CONFIRMED · found by P02
- **Where:** `ui/library.js:1697` (1538, 1987, 1314, 2413); `ui/main.js:711`, `:893`
- **What:** Each card's wiring walks the DOM by attribute selector; also in `updateCovers` and the import screen.
- **Scenario:** A 1,300-card render: an estimated 15-90 ms of lookups, paid again in `updateCovers`.
- **Fix (recommendation):** Pass the element into `wireGrouping`, or use a key→element Map built once per render.
- **Verifier:** Confirmed; timing plausible, not measured.

**LIB-110 · Every selection change re-runs the whole-collection filter and a full drawer relayout** — perf · CONFIRMED · found by U07
- **Where:** `ui/library.js:2202`, `:2175-2192`
- **What:** `paintFrameSelection` → `paintFlags` → `applyFlagFilter` on every click and arrow step, though flags didn't change.
- **Scenario:** Holding ArrowRight in a 1,000-frame drawer with Hide rejects: estimated 2-10 ms per step.
- **Fix (recommendation):** Call `applyFlagFilter` only on flag/filter changes; skip relayout when the visible set is unchanged.
- **Verifier:** Confirmed; flag changes already call it separately, so removal is safe.

**LIB-111 · Duplicated helpers in the drawer and grid code** — refactor · CONFIRMED · found by U07
- **Where:** `ui/library.js:1811` (499-503, 2218-2223, 2316-2322, 2694-2705, 610-612, 2394-2405, 2539-2560)
- **What:** Crumb HTML, flag-map writes, pileUpdate's reconcile lines and context-menu construction are copied rather than shared.
- **Scenario:** The copies have already drifted (Reset doesn't pause the scan or reconcile, unlike `pileUpdate`).
- **Fix (recommendation):** Use `libraryCrumbs()`, add `setFlags()`, give `pileUpdate` a keepLoupe option, share `buildCtxMenu()`.
- **Verifier:** Confirmed.
- Also covers LIB-132 (R02): crumbs are built in four places; the import and library merge bars are near-identical inline-styled builders (only one sets z-index); the grid menu reuses the `frame-menu` id.

**LIB-112 · Closing a drawer during a scan triggers a full grid rebuild instead of the in-place partial update** — sequencing · CONFIRMED · found by P02
- **Where:** `ui/library.js:1822` (957-982, 2738-2741, 2855-2860); `app/src-tauri/src/library_cmds.rs:724-735`
- **What:** Deferred partials are applied with `renderCollectionLive`, a full rebuild, not `applyPartialLive`; every partial re-sends the whole clustering.
- **Scenario:** Culling during a 1,300-frame import: each drawer close costs an estimated 30-100 ms plus thumbnail churn; each partial about 260 KB of JSON.
- **Fix (recommendation):** Apply held partials via `applyPartialLive` while scanning; keep full renders for the final result.
- **Verifier:** Confirmed; magnitudes estimated.

**LIB-113 · The pile drawer shows 320 px thumbnails at up to 560 px tall, so small piles cull from upscaled blur** — ux · CONFIRMED · found by S14
- **Where:** `ui/library.js:1684`
- **What:** The drawer always requests 320 px thumbnails; no URL accounts for `devicePixelRatio`.
- **Scenario:** A 3-frame pile in a 1600-wide drawer is about 2.5× upscaled at 150% scaling, where the user chooses between near-duplicates.
- **Fix (recommendation):** Request a size from tile height × aspect × DPR, rounded to a few fixed sizes; best after LIB-9 makes decodes cheap.
- **Verifier:** Confirmed; the finding's 3× is about 2.5×.

**LIB-114 · Stale or misleading doc comments: openLoupeG, refreshRanking, showGridMenu** — docs-drift · CONFIRMED · found by U07
- **Where:** `ui/library.js:1967` (1971-1973, 2369-2371, 2392)
- **What:** `openLoupeG` is the whole grouping (not the winner) and isn't cleared on close; the grid menu comment says singles can be renamed but rename is offered only for count > 1; the refreshRanking comment overstates bus-triggered refresh.
- **Scenario:** A builder publishing `quality/ranked` from MCP expects the grid to update; it repaints with old scores (hypothetical).
- **Fix (recommendation):** Correct the three comments; optionally fetch scores and use `samePath` in `refreshRanking`.
- **Verifier:** First two confirmed; the refreshRanking part is weaker and the MCP scenario hypothetical.

**LIB-115 · "Dissolve" is described as returning frames to drafts or to re-clustering, but dissolved frames become loose and are never re-grouped** — naming-drift · CONFIRMED · found by R05
- **Where:** `ui/library.js:2058`, `:2076`; `crates/library/src/lib.rs:52-55`; `crates/catalog/src/lib.rs:544`, `:558`, `:1626`, `:2953-2973`; `app/src-tauri/src/library_cmds.rs:449`, `:484`
- **What:** The tooltip and comments promise a return to draft piles; `loosen_pile` makes the photos loose for good. "Unpiled" is a pre-v14 word.
- **Scenario:** The user expects frames to fold back into drafts and gets loose singles that never regroup.
- **Fix (recommendation):** Tooltip "its photos stay in the collection as loose photos"; replace "unpiled" with "loose".
- **Verifier:** Confirmed.

**LIB-116 · Dissolve and grid-menu Merge swallow failures as unhandled rejections; Merge renders twice** — error-handling · CONFIRMED · found by U07
- **Where:** `ui/library.js:2075` (2078, 2417-2422, 605-617)
- **What:** No catch, so failures only reach the global rejection log; Merge re-renders after `pileUpdate` already did.
- **Scenario:** A failed Dissolve looks like a dead button; a successful merge rebuilds the grid twice.
- **Fix (recommendation):** Catch and report in both handlers; drop the redundant render.
- **Verifier:** Confirmed (the failure is logged, but not shown).

**LIB-117 · Library Ctrl+Z does nothing while a range input (the similarity slider) has focus** — ux · CONFIRMED · found by S09
- **Where:** `ui/library.js:2363`; `ui/develop.js:1723`
- **What:** The undo handler skips all inputs, including `type=range`; Develop exempts range.
- **Scenario:** After touching the slider, drag a frame and press Ctrl+Z: nothing happens.
- **Fix (recommendation):** Use Develop's text-entry test.
- **Verifier:** Confirmed.

**LIB-118 · Rename-in-place is written three times, and the two pile copies have already diverged** — refactor · CONFIRMED · found by R02
- **Where:** `ui/library.js:2962` (3008-3071); `ui/main.js:817-838`
- **What:** Only the drawer copy has the `settled` guard; the copies update `g.name` differently.
- **Scenario:** Hypothesis: a grid rename can commit twice (see LIB-68); a promotion-rule change needs two edits.
- **Fix (recommendation):** Extract `inlineEdit(...)` with the guard and a single `namePile(g, name)`.
- **Verifier:** Divergence confirmed; the double commit is plausible, not traced.

**LIB-119 · Naming a draft pile makes two undo steps, and the first Ctrl+Z leaves a named draft** — ux · CONFIRMED · found by S09
- **Where:** `ui/library.js:2980` (3047-3052); `app/src-tauri/src/mutations/pile.rs:221-222`
- **What:** `pile/name` and the promoting `pile/update` each push a history entry.
- **Scenario:** Name a draft "Sunset", press Ctrl+Z once: it goes back to draft but keeps the name.
- **Fix (recommendation):** One request that renames and keeps in one transaction and one history entry.
- **Verifier:** Confirmed. (LIB-58 also notes this.)

**LIB-120 · The grid rename's plain-name branch has no error handling** — error-handling · CONFIRMED · found by S09
- **Where:** `ui/library.js:2992` (2980-2990)
- **What:** A failed `pile/name` throws out of commit, skipping the re-render, so the input stays.
- **Scenario:** A catalog-busy error leaves the rename box open with no visible feedback.
- **Fix (recommendation):** try/catch with an error message and an unconditional re-render, as the drawer copy does.
- **Verifier:** Confirmed; correction: the rejection is logged via the global handler.

**LIB-121 · Drawer rename rewrites the breadcrumb to the stack level after the drawer has closed** — correctness · CONFIRMED · found by U08
- **Where:** `ui/library.js:3027` (3027-3034, 1810-1814, 2043-2048, 500-502, 3315-3326)
- **What:** `restoreTitle` always writes the three-level crumb after the awaited rename, without checking the drawer is still open.
- **Scenario:** Type a name, click outside the drawer: it closes, then the crumb shows "… > Beach" with no stack open.
- **Fix (recommendation):** Return early unless the drawer is open; one crumb builder.
- **Verifier:** Confirmed.

**LIB-123 · packHeight loops forever if a footprint is wider than the column count** — correctness · CONFIRMED · found by U08
- **Where:** `ui/library.js:3759` (3664-3668, 3905)
- **What:** The row loop has no exit when `w > cols`; safe only because the minimum is 4 columns and the widest tile is 4.
- **Scenario:** Someone tunes `large` to `wL: 5` (TILE_TIERS is documented as the tuning knob): Welcome hangs the webview.
- **Fix (recommendation):** Clamp `w` to `cols`, or break when `w > cols`.
- **Verifier:** Confirmed; latent, not reachable today.
- Also covers LIB-150 (P-C6), whose orientation half is LIB-126.

**LIB-125 · Welcome slideshows keep running while Welcome is hidden** — resource · CONFIRMED · found by S14
- **Where:** `ui/library.js:3858` (3836-3866, 3573); `ui/main.js:369`; `ui/index.html:140`, `:617`
- **What:** Slideshows stop only when tiles leave the DOM, but views are hidden with `display:none`, so up to ten timers keep ticking and decoding in Library and Develop. Nothing honours visibility or reduced motion.
- **Scenario:** During a Develop session, about two image fetch+decodes per second continue unseen, some cold.
- **Fix (recommendation):** Skip ticks unless Home is active and the page visible; resume on `showHome`; honour `prefers-reduced-motion`; consider one shared timer.
- **Verifier:** Confirmed; per-tick cost is small since most samples are cached.
- Also covers LIB-143 (P-C5): on an idle Home about 77% of the time a crossfade is running (estimated).

**LIB-126 · Home packs with landscape footprints even when home_data already says a tile is portrait** — ux · CONFIRMED · found by S02
- **Where:** `ui/library.js:3919` (3711-3722, 4028)
- **What:** Packing assumes landscape and the probe switches known-portrait tiles afterwards, so the filler count is computed for the wrong layout.
- **Scenario:** Two portrait-heavy shoots leave holes or a ragged last row.
- **Fix (recommendation):** Use portrait footprints when `c.portrait` is true; probe only when unknown.
- **Verifier:** Confirmed.

**LIB-127 · Fillers can repeat frames already on screen as a cover, slideshow frame or nominee** — ux · CONFIRMED · found by U08
- **Where:** `ui/library.js:3934` (3935, 3797-3812, 4026, 3837)
- **What:** The on-screen set uses raw sample slices while tiles draw filtered lists, and slideshows cycle six samples, not two.
- **Scenario:** Slideshow samples 3-6 can also appear as fillers next to their own tile.
- **Fix (recommendation):** Build the on-screen set from the same filtered lists the tiles render.
- **Verifier:** Confirmed.

**LIB-128 · Home collection open and stack merges fail silently** — error-handling · CONFIRMED · found by U08
- **Where:** `ui/library.js:4016`, `:2900`, `:3092-3096`, `:2709-2710`
- **What:** `openColl` turns a describe error into null and does nothing; merges have no catch, skipping cleanup.
- **Scenario:** Clicking a Home tile for an unplugged drive does nothing; a failed merge leaves the grid unchanged with no message.
- **Fix (recommendation):** Log and show the same error the frame drag shows; move merge cleanup into `finally`.
- **Verifier:** Confirmed.

**LIB-129 · A pending location restore can take the user away from where they navigated; the comment says an explicit open supersedes it, but it does not** — sequencing · CONFIRMED · found by U06
- **Where:** `ui/library.js:407` (391-414, 737)
- **What:** The restore checks its flag only before its awaits, then calls `enterCollection` unconditionally.
- **Scenario:** First Library visit with a remembered folder on a slow drive; the user moves to Home and opens something; the restore then switches back to Library and opens the old collection.
- **Fix (recommendation):** After each await, return if a collection is open or Library is not active, or use a navigation token.
- **Verifier:** Confirmed.

**LIB-131 · renderLibraryRoot has no error handling and no supersede check after library_collections** — error-handling · CONFIRMED · found by U06
- **Where:** `ui/library.js:435` (441-456); `crates/library/src/lib.rs:106-136`
- **What:** A rejection leaves "Reading library…" forever; a late reply overwrites the body even if a collection was opened meanwhile.
- **Scenario:** Click the Library crumb, then quickly open a Home tile: the collection's header shows over root cards until its next render.
- **Fix (recommendation):** try/catch with an empty state; return after the await if a collection is open.
- **Verifier:** Confirmed.

**LIB-133 · enterCollection has grown many jobs, and its re-adopt branch has drifted from the fresh-scan branch (no undecodable refresh)** — refactor · CONFIRMED · found by R02
- **Where:** `ui/library.js:773` (773-785 vs 833-847, 815-821 vs 866-872, 1513-1518)
- **What:** About 160 lines covering a dozen jobs; the re-adopt branch copied flags/dims loading but not the undecodable refresh; the focusFrame block is duplicated.
- **Scenario:** Re-enter a scanning collection after visiting the root: no ⚠ badges for the visit (also noted in LIB-108).
- **Fix (recommendation):** Extract `loadCollectionSideData(c, here)` and `focusPileOf(filename)`; leave `enterCollection` choosing between re-adopt and scan.
- **Verifier:** Confirmed.

**LIB-134 · Flags load only after library_open, paint only after the incremental scan, and a late library_flags reply overwrites flags pressed meanwhile** — ux · CONFIRMED · found by S04
- **Where:** `ui/library.js:847` (780, 802-814, 837, 865)
- **What:** Flags are requested after the seed returns, assigning them triggers no repaint, and the reply replaces the map wholesale.
- **Scenario:** Re-open a culled collection with Hide rejects on: rejected piles stay visible until the scan ends; a pick pressed in that window can be overwritten.
- **Fix (recommendation):** Fetch flags in parallel with `library_open`, repaint on arrival, merge under optimistic entries.
- **Verifier:** Confirmed; the overwrite window is narrow.

**LIB-135 · Background renders overwrite the window title while the user is in Develop or Home** — ux · CONFIRMED · found by U06
- **Where:** `ui/library.js:1438` (145, 166, 585)
- **What:** `renderCollection` always sets the title, and is reached from scan completion, the undecodable re-check and pile reloads whatever view is active.
- **Scenario:** Open Develop during a scan; when it finishes the title becomes "Safari — Storylight" until the next step.
- **Fix (recommendation):** Set the title on navigation, or only when Library is active.
- **Verifier:** Confirmed.

**LIB-136 · A reorder held during a scan is lost and left behind when the scan fails** — correctness · CONFIRMED · found by U06
- **Where:** `ui/library.js:873` (700-702, 853-858)
- **What:** Held orders are applied and cleared only on success; the catch neither sends nor clears.
- **Scenario:** Reorder during a scan that fails: the order is never stored, and a later successful scan re-imposes the stale order.
- **Fix (recommendation):** In the catch, send the held order against stored piles or delete it, and log it.
- **Verifier:** Confirmed; scan failure is rare.

**LIB-138 · library_add_collection rejects a drive root or a UNC share root ("Folder has no name")** — correctness · CONFIRMED · found by P-C2
- **Where:** `app/src-tauri/src/library_cmds.rs:1419`; `crates/ingest/src/pathkey.rs:135-149`; `crates/catalog/src/lib.rs:1321-1325`
- **What:** `Path::file_name()` is None for `P:\` and `\\nas\photos`, though the catalog supports drive-root collections.
- **Scenario:** Adding a dedicated photo drive's root or a NAS share fails with "Folder has no name".
- **Fix (recommendation):** Use `pathkey::display_name`, as `library_new_pile` does.
- **Verifier:** Confirmed.

**LIB-140 · Symlinked files in a collection folder are not shown** — correctness · CONFIRMED · found by P-C2
- **Where:** `crates/library/src/lib.rs:119` (486, 538, 575); `crates/ingest/src/lib.rs:240`
- **What:** walkdir doesn't follow links by default, so `file_type().is_file()` is false for file symlinks and every walker skips them.
- **Scenario:** A "best of" folder of `mklink` file links shows 0 photos.
- **Fix (recommendation):** Use `e.path().is_file()` (follows the link), treating broken links as absent.
- **Verifier:** Confirmed; uncommon setup.

**LIB-142 · A collection card whose folder is missing shimmers forever (img.thumb.ph with no src)** — perf · CONFIRMED · found by P-C5
- **Where:** `ui/library.js:447`; `ui/index.html:287`, `:703`; `crates/library/src/lib.rs:157`; `ui/main.js:110`
- **What:** A card with no cover keeps the shimmer class, and an img with no src fires neither load nor error, so the infinite animation never stops.
- **Scenario:** With the archive drive unplugged, each "folder missing" card animates while the screen is idle, and implies a picture is coming.
- **Fix (recommendation):** Render coverless cards without `.ph` (use the "no picture" card).
- **Verifier:** Confirmed; magnitude is a guess.

**LIB-144 · Welcome has no useful empty states: first-run text has no Import action, and after the first import (or with the library drive unplugged) it shows a lone Import tile** — ux · CONFIRMED · found by P-C6
- **Where:** `ui/library.js:3873` (3886-3890, 3945-3948); `app/src-tauri/src/library_cmds.rs:1081-1087`, `:1172`
- **What:** With no collections, Welcome shows text only; otherwise it draws only recents and piles, so right after a first import or with the drive unplugged it is one Import tile and nothing else.
- **Scenario:** A new user imports a card and goes to Welcome: blank apart from the Import tile, no mention of the new collection or the missing drive.
- **Fix (recommendation):** Fall back to the newest registered collections, note disconnected drives, and add Import/"Add a folder you already have" tiles to the empty state.
- **Verifier:** Confirmed; header tabs mean it's not a dead end. TODO #87 covers only the post-corruption case.

**LIB-147 · No list is virtualised: a 2,000-frame pile drawer or a 20k-frame import event builds and wires every node** — perf · CONFIRMED · found by P-C6
- **Where:** `ui/library.js:1675` (1716-1761, 1996-2011, 2098-2118, 1311-1313); `ui/main.js:613`, `:791-804`
- **What:** Every frame gets a figure and several listeners; ranks rebuild the panel; the partial absorbed-node loop is O(unmatched × frames).
- **Scenario:** A 2,000-frame pile: estimated 50-100 ms build plus about 10k listener registrations, then a second rebuild; a 20k-shot import event builds 20k images.
- **Fix (recommendation):** Window the drawer and expanded event, delegate listeners, build a frame→grouping map per partial.
- **Verifier:** Mechanism confirmed; timings not measured.

**LIB-148 · A collection with 0 frames (or only child collections) shows an empty grid with no explanation and live toolbar buttons** — ux · CONFIRMED · found by P-C6
- **Where:** `ui/library.js:1484` (1449-1480, 901-907)
- **What:** With no groupings the header, full action bar and an empty grid render; there is no "no photos" message.
- **Scenario:** Add an empty folder: blank body, with sharpness and reset buttons that do nothing visible.
- **Fix (recommendation):** Show an empty message and hide frame-only actions when there are no groupings after the scan.
- **Verifier:** Confirmed for empty folders; a parent with only children does show the child strip.

**LIB-152 · updateCovers rebuilds every card whenever ranking lands, which happens on every collection open** — perf · PLAUSIBLE · found by S03, P02 (×2)
- **Where:** `ui/library.js:1984` (1974-1980, 1561-1577, 2015, 1098-1110); `app/src-tauri/src/library_cmds.rs:1248`
- **What:** Each ranking update replaces every card's innerHTML and re-wires it, possibly twice per open.
- **Scenario:** Opening a 1,300-frame collection likely costs about 30-100 ms of main thread (estimate) and a visible sheet reload on every pile.
- **Fix (recommendation):** Dedupe the double refresh, use a key→element Map, swap only img src where the sample changed.
- **Verifier:** Mechanism real, but the saving is overstated: ranking changes the sheet list of nearly every multi-frame pile, so a diff would skip few cards. Timing not measured.

**LIB-153 · library_cmds (a Tauri command module) is the home of shared pile logic that mutations and MCP import** — refactor · PLAUSIBLE · found by R01
- **Where:** `app/src-tauri/src/library_cmds.rs:453` (124, 239, 309, 412, 537, 1826); `app/src-tauri/src/mutations/mod.rs:79-92`; `mutations/pile.rs:66-67`; `app/src-tauri/src/mcp.rs:156`, `:951`, `:1757`
- **What:** The catalog-to-UI pile model lives in a command module that other modules import, so non-Tauri callers (slcli, tests) can't reuse it.
- **Scenario:** Any non-Tauri caller of the pile model has to compile the command module.
- **Fix (recommendation):** Move these into a plain `piles.rs` (or a library-crate module taking `&Catalog`), leaving thin command wrappers.
- **Verifier:** The claimed comment mismatch in pile.rs is accurate for pile.rs itself, so that part is weak; the placement point stands. Maintainability only.

**LIB-155 · Scan partials re-send the whole grouping list every ~1.2 s through Tauri eval on the window thread** — sequencing · PLAUSIBLE · found by P01
- **Where:** `app/src-tauri/src/library_cmds.rs:732` (721-735); `ui/library.js:957`
- **What:** Each partial emits every grouping found so far; Tauri's emit goes through eval, likely dispatched on the main thread.
- **Scenario:** A 60 s scan of 4,000 frames may push about 50 MB through ExecuteScript plus parsing (estimate).
- **Fix (recommendation):** Delta-encode partials; keep the full list in the final reply.
- **Verifier:** Emission pattern confirmed; window-thread cost not measured.

**LIB-156 · pile/reset reads, resets, re-clusters and records in separate transactions, so its undo can delete piles made meanwhile** — concurrency · PLAUSIBLE · found by X01
- **Where:** `app/src-tauri/src/mutations/pile.rs:102` (103-128)
- **What:** A pile edit landing during the reset's scan is captured in `after` and stamped with the reset's id, so undoing the reset may remove it without a conflict.
- **Scenario:** Likely: Claude creates a pile over MCP during the user's Reset; Ctrl+Z removes Claude's pile too.
- **Fix (recommendation):** Stamp only piles the reset created, or serialise pile edits per collection during a reset.
- **Verifier:** Concurrency is possible (one thread per topic); how the scan's draft persist treats a concurrent pile was not established.

**LIB-157 · Hypothesis: justified rows can wrap, from per-tile rounding and a scrollbar that appears or disappears after layout** — correctness · PLAUSIBLE · found by U07
- **Where:** `ui/library.js:1957` (1933, 1963-1965); `ui/index.html:1018`
- **What:** Tile widths are rounded independently with no remainder handling, and a scrollbar appearing after layout shrinks the width with no re-layout trigger.
- **Scenario:** If it happens, the last tile of each row drops to its own line.
- **Fix (recommendation):** Floor widths and give the remainder to the last tile; `scrollbar-gutter: stable` or a ResizeObserver.
- **Verifier:** Mechanism real; the wrap was not observed.

**LIB-158 · Filler validation waits on every probe before drawing any filler; loaders duplicate whenPaintable** — refactor · PLAUSIBLE · found by U08
- **Where:** `ui/library.js:3610` (3964-3976, 3730-3740, 3543-3547, 3563-3580)
- **What:** Three hand-rolled image loaders sit beside `whenPaintable`; fillers render only after all probes settle.
- **Scenario:** Likely: one slow cold thumbnail holds back every filler on a fresh catalog (not measured).
- **Fix (recommendation):** Implement validation via `whenPaintable`, re-render in batches, cap concurrency.
- **Verifier:** Duplication confirmed; the delay is an unmeasured hypothesis.

**LIB-159 · The library root re-describes every collection on each visit behind a blank "Reading library…"** — sequencing · PLAUSIBLE · found by P06
- **Where:** `ui/library.js:434`; `app/src-tauri/src/library_cmds.rs:54-70`; `crates/library/src/lib.rs:874-884`
- **What:** The root blanks and re-lists every top-level collection although the previous list is in memory.
- **Scenario:** Likely 0.1-0.6 s blank per visit warm (estimate), more cold.
- **Fix (recommendation):** Paint the cached list first, then swap in the fresh one.
- **Verifier:** Mechanism real; workload overstated (top-level only) and unmeasured.

**LIB-160 · File names that are not valid UTF-16 become U+FFFD keys that cannot reopen the file** — correctness · PLAUSIBLE · found by P-C2
- **Where:** `crates/library/src/lib.rs:619` (623); `crates/ingest/src/pathkey.rs:75-82`; `crates/ingest/src/lib.rs:252-253`
- **What:** Lossy string conversion turns unpaired surrogates into U+FFFD; such names match no file and can collide.
- **Scenario:** Likely a permanently broken tile that can't be opened, and flags written to a non-existent path.
- **Fix (recommendation):** Skip and log entries whose name isn't valid Unicode, or show them as unsupported.
- **Verifier:** Code matches; end-to-end effects not traced; such names are rare.

**LIB-161 · read_piles can send loose frames with a lowercased filename while scan frames keep the camera's case; the UI keys several maps by exact filename** — correctness · PLAUSIBLE · found by P-C3
- **Where:** `app/src-tauri/src/library_cmds.rs:486` (459-460); `crates/catalog/src/lib.rs:381-391`, `:870`, `:904`, `:927`, `:2846-2856`; `ui/library.js:1597`, `:1627`, `:1650`, `:819`, `:865`
- **What:** Rows created by flag/EXIF/stats store the lowercased filename; only grouping placement restores case. Until then, loose frames arrive lowercase while scores and focus matching use exact case.
- **Scenario:** Likely: ten frames copied into a grouped folder show as `img_1234.cr3` with no sharpness badge until the incremental scan runs.
- **Fix (recommendation):** Store the real directory-entry name when creating rows; fix the comment.
- **Verifier:** Storage behaviour confirmed and transient; UI lookups not verified end to end.

### NIT

**LIB-162 · Comments narrate history instead of current behaviour** — comment-rule · CONFIRMED · found by U16
- **Where:** `app/src-tauri/src/library_cmds.rs:17` (26-28, 108, 119-121, 361-363, 467-468, 520-522, 611-615, 657-658, 765-766, 875-877, 910-911, 1294-1297, 1550-1552, 1788); `docs/architecture/library.md:70-72`, `:142-143`
- **What:** Tombstones for deleted commands and "used to"/"as before"/"review of …" narration.
- **Scenario:** Breaks the comments-describe-current-only rule.
- **Fix (recommendation):** Delete tombstones; reword the rest as present-tense rules.
- **Verifier:** Verified verbatim.

**LIB-163 · Names that no longer match their job: pathkey_of "mailbox key", grouping_marker_tests, shadowed `done`** — naming-drift · CONFIRMED · found by U16
- **Where:** `app/src-tauri/src/library_cmds.rs:34` (36-38, 600, 620, 649, 1258, 1623, 1824); `docs/async.md:168`
- **What:** No mailbox exists; no grouping marker exists; `done` means two things; an unshared Arc; analysis code after the test module; redundant `(async)`.
- **Scenario:** Readers hunt for things that don't exist and misread the early-return logic.
- **Fix (recommendation):** Rename (`scan_key` using `pathkey::canon`, `grouping_completion_tests`, `complete`), drop the Arc, move code above tests.
- **Verifier:** Confirmed.

**LIB-164 · pile/changed doc lists causes update|undo|redo but pile/order publishes cause "order"** — docs-drift · CONFIRMED · found by U27
- **Where:** `app/src-tauri/src/mutations/pile.rs:27`; `order.rs:46`; `ui/library.js:580`
- **What:** The documented cause list is missing "order".
- **Scenario:** A new subscriber ignores or mis-handles "order".
- **Fix (recommendation):** Add "order" to the doc.
- **Verifier:** Confirmed.

**LIB-165 · scan_smoke and grouping_sweep re-hard-code clustering constants (pass-2 reach = gap*4, gap_secs = 120)** — refactor · CONFIRMED · found by U36
- **Where:** `crates/library/examples/scan_smoke.rs:47`; `crates/library/examples/grouping_sweep.rs:13`; `crates/library/src/lib.rs:91`, `:682`
- **What:** The examples copy the reach factor and default gap.
- **Scenario:** Changing them in lib.rs leaves the examples reporting stale values.
- **Fix (recommendation):** Expose `GroupingParams::pass2_reach()` and use `..GroupingParams::default()`.
- **Verifier:** Confirmed; examples only.

**LIB-166 · Orphaned and stacked doc comments: a removed fn's doc on collections_from_registry, assess_sharpness's doc on the Sharpness struct** — style · CONFIRMED · found by U18
- **Where:** `crates/library/src/lib.rs:870` (897-908, 915, 73)
- **What:** A stale "import ledger" paragraph tops one doc; the VoL doc sits on the struct, leaving `assess_sharpness` undocumented; `Collection.present` still mentions the ledger.
- **Scenario:** `cargo doc` describes the wrong things.
- **Fix (recommendation):** Delete the stale paragraph, move the VoL doc, say "catalog".
- **Verifier:** Confirmed.

**LIB-167 · Comments narrate history (removed features, old bugs, review commits)** — comment-rule · CONFIRMED · found by U07
- **Where:** `ui/library.js:2128` (1553-1555, 1579, 1708-1709, 1715, 1886-1891, 1995, 2132-2133, 2745)
- **What:** Comments describe past behaviour and review history.
- **Scenario:** Breaks the comment rule.
- **Fix (recommendation):** Rewrite as present-tense statements; history to commits.
- **Verifier:** Confirmed as quoted.
- Also covers LIB-171 (U06): the same rule broken at `ui/library.js:909`, 225-227, 375-383, 494-496, 770-772, 829-832, 1097.

**LIB-168 · scatterAngles comment says deeper sheets lean further, but the magnitude is random per sheet** — style · CONFIRMED · found by U06
- **Where:** `ui/library.js:338`
- **What:** `mag = 4 + rnd()*10` ignores depth.
- **Scenario:** A reader tuning the look expects a gradient that isn't there.
- **Fix (recommendation):** Scale by depth or change the comment to "4-14°".
- **Verifier:** Confirmed.

**LIB-169 · Small leftovers: dead parameter and branch, a duplicate X-button handler, mixed terminology, drag highlight left behind** — style · CONFIRMED · found by U08
- **Where:** `ui/library.js:3585` (3797, 3823, 4004, 3275-3277, 3089, 3476, 2733-2742); `ui/main.js:396-401`
- **What:** Constant `homeStyle`, an unreachable count-1 caption, a duplicate X1 handler, "piles selected" counting singles, a redundant lowercase map entry, and a possibly stale drop highlight.
- **Scenario:** None user-breaking.
- **Fix (recommendation):** Remove the dead code and duplicate listener; use the grid menu's noun logic.
- **Verifier:** Items 1-5 confirmed; item 6 (stale highlight) is weak.

**LIB-170 · Library root card says "1 photos"** — style · CONFIRMED · found by U06
- **Where:** `ui/library.js:452`, `:1341`, `:1455`
- **What:** Hand-written plurals skip the shared `plural()` helper.
- **Scenario:** "1 photos", "1 piles".
- **Fix (recommendation):** Use `plural()`.
- **Verifier:** Confirmed.

### Already tracked, still true

- **LIB-42** · record_recent_collection / record_recent_photo write the catalog on the window thread and can wait on the writer mutex — TODO #166(d) (sync_commands.rs allow-list) — CONFIRMED (MED). The tracked reason ("order matters") is weak for recents because the timestamp is taken server-side, so these two could go async now. Also covers LIB-122 (U08, same issue for `record_recent_photo`, LOW).
- **LIB-77** · Undo of "Reset to drafts" brings kept piles back but not the user's order — REVIEWS-WANTED: 7529be9 open LOW — CONFIRMED for the order loss (LOW); the loose-photo half was refuted by the verifier.
- **LIB-82** · Welcome tile thumbnail URLs still carry no version — CODE-REVIEW-FINDINGS #19 residue / TODO #99 "Still open" — CONFIRMED (LOW). Also covers LIB-124 (U08).
- **LIB-100** · Grouping time order and gaps use file mtime, not EXIF capture time — TODO #60 (still-open part) — CONFIRMED (LOW).
- **LIB-154** · Blocking file and catalog I/O runs directly on the async runtime in the scan, import and thumb:// paths — CODE-REVIEW-FINDINGS #21 (mentions the seed blocking thumb:// responses) — PLAUSIBLE (LOW); tokio work-stealing makes the claimed stall unlikely.
