## Cross-cutting: naming, duplication, architecture (XC)

This area covers problems that span crates and the UI: how commands use threads, how path keys are built, helpers copied between crates, terms that have drifted (pile, stack, grouping, photo, image, frame), and comments that tell history. The code works, but each concept has several homes, and the docs about threading are partly wrong. Fix these first. **XC-1**: window-thread catalog writes wait on the writer mutex while a sidecar seed parses a whole folder (HIGH; tracked under TODO #166(d), see the last subsection). **XC-2**: `#[tauri::command(async)]` puts blocking work on tokio workers, and CONTRIBUTING says it doesn't (MED, partly tracked). **XC-3**: every Fujifilm RAF is rejected by the raw header guard. **XC-6**: path-keyed maps lose flags, dims and undecodable badges for folder or file names that contain non-ASCII capitals.

### MED

**XC-3 · looks_like_raw rejects every Fujifilm RAF, so RAF files get no thumbnail, preview, Develop decode, analysis or capture time** — correctness · CONFIRMED · found by U20, U02 (×2)
- **Where:** `crates/ingest/src/lib.rs:410` (also `crates/ingest/src/lib.rs:420`, `:537`, `crates/ingest/src/capture.rs:196`, `crates/library/src/lib.rs:971`, `app/src-tauri/src/main.rs:129-131`, `crates/pipeline/src/lib.rs:1830`, `crates/pipeline/examples/find_blown.rs:43`, `crates/ingest/src/lib.rs:24`)
- **What:** The header guard accepts only `II`/`MM` at offset 0 or `ftyp` at offset 4. A RAF starts with `FUJIFILMCCD-RAW `, so it fails both checks, even though `raf` is in RAW_EXTS and rawler 0.6 can decode it.
- **Scenario:** Import a card of .RAF files. The copy works. After that, thumbnail_jpeg bails at :421, preview_rgba8 bails at :538, guarded_decode and the capture-time read return None, and decodes_as_raw is false, so Develop sends the file to the non-raw loader. The grid shows broken tiles and every frame shows "Open failed" in Develop.
- **Fix (recommendation):** Accept `b"FUJIFILMCCD-RAW"` at offset 0 in `ingest::looks_like_raw`. Make `pipeline` decode_raw and `find_blown` call one shared copy (see XC-16). Add a table-driven header test with one entry per RAW_EXTS extension. Most Fuji bodies use X-Trans, so the full Develop decode may still fail further down the Bayer GPU pass. Thumbnails and previews would work once the guard is fixed.
- **Verifier:** Confirmed by reproduction reading. RAF is the only RAW_EXTS entry the guard rejects, and docs/slcli.md:182 lists RAF as supported. Rated MED because JW shoots CR3 only.

**XC-6 · Path-keyed maps mix ASCII lowercasing (Rust canon) with Unicode toLowerCase (JS), so flags, dims and undecodable entries are lost for non-ASCII folder or file names** — correctness · CONFIRMED · found by P-C3, R02 (×2)
- **Where:** `ui/library.js:2125` (also `crates/ingest/src/pathkey.rs:38-46`, `crates/catalog/src/lib.rs:1400-1420`, `ui/library.js:59`, `:143`, `:159-165`, `:780`, `:783/838`, `:846-847`, `:1895`, `:2219-2220`, `:2317-2318`, `:2333`, `:3476`; local normalisers at `ui/library.js:573` samePath, `:673` heldKey, `ui/develop.js:1708` sameDevPath)
- **What:** The catalog returns keys in canon form, which lowercases ASCII only. The UI looks them up with `toLowerCase()`, which also folds É, Ö, Å and other non-ASCII capitals, so the two keys never match. Flags set during the session still show, because the flag/changed handler re-keys with JS lowercasing, so two sources disagree on the key for the same photo.
- **Scenario:** In collection `E:/Photography/2026/Évora` the user picks 30 frames, then restarts. `library_flags` returns `…/Évora/img_0001.cr3` and flagOf looks up `…/évora/img_0001.cr3`. Every pick shows as unflagged, the picks filter hides them, and the undecodable badge and stored dimensions fail the same way.
- **Fix (recommendation):** Add one JS `pathKey(p)` that mirrors canon: backslash to slash and ASCII-only lowercase (`s.replace(/[A-Z]/g, c => c.toLowerCase())`). Use it for every map key and equality check, and retire samePath, heldKey and sameDevPath. Better still, have commands send keys the UI never re-derives.
- **Verifier:** pathkey canon uses to_ascii_lowercase and its test keeps `e:/Übung`. The maps pass through raw, and the JS lookups fold non-ASCII. MED: wrong results, but only for such paths.
- Also covers XC-26. Three local copies of the normaliser exist, and several map lookups lowercase without converting backslashes. That miss is a hypothesis, because the backend normally hands out canonical paths.

**XC-7 · Wire-adjacent comments that misstate the contract** — docs-drift · CONFIRMED · found by P-C3
- **Where:** `ui/library.js:16` (also `app/src-tauri/src/library_cmds.rs:1175-1186`, `:33-37`, `ui/library.js:3461`)
- **What:** The `undecodable` comment says the map is keyed by lowercased filename and is per collection only. In fact the keys are full canonical paths, and Home fills the same map with the whole catalog. The collection_image_counts doc says it is a sync command on the blocking pool, but it is `(async)`, and a sync command would run on the window thread. `pathkey_of` is called "the mailbox key", but the mailbox has been replaced by a bus subscription.
- **Scenario:** A builder who trusts the undecodable comment keys a new lookup by filename and gets no matches. A builder who trusts the collection_image_counts doc writes a new directory-reading command as a plain sync fn, which then runs on the window thread.
- **Fix (recommendation):** Reword the three comments to match current behaviour: full-path keys and two scopes, async off the window thread, and the pause-subscription key.
- **Verifier:** Checked library.js:16-17 against library_undecodable (:1554-1557) and Home (:3461-3464), the doc at :1181-1182 against the `(async)` attribute at :1186, and pathkey_of :34-37. MED because the docs mislead on the window-thread rule.

### LOW

**XC-8 · Comments narrate history (comment rule)** — comment-rule · CONFIRMED · found by S02, S15, U13, X07, S08, U25, R03, S09, U21, X02, S01, S14, P03, S03, U33, S05, U08, X06, P-C1, P-C5, P-C6 (×21)
- **Where:** `app/src-tauri/src/main.rs:579` and many more. A representative set: `main.rs:557, 581-583, 682, 824, 1285, 1327, 1437-1441, 1453-1457, 1520-1524, 1544, 1576-1583, 1783, 1928`, `app/src-tauri/src/uistate.rs:6-8`, `crates/catalog/src/lib.rs:1104-1108, 2595-2600`, `crates/catalog/src/schema.rs:3-6`, `crates/catalog/src/xmp.rs:55-58, 116-135`, `crates/ingest/src/lib.rs:595-596, 650-656`, `crates/library/src/lib.rs:310-316`, `crates/metrics/src/lib.rs:166-169, 192-206`, `app/src-tauri/src/tasks.rs:387-390, 704-705`, `ui/library.js:225-227, 375-379, 3126-3131, 3568-3572, 3583-3584, 3702-3704`, `ui/develop.js:1085-1091, 1604-1607, 1733-1736`, `ui/main.js:394-395`, `ui/loading.js:215-220, 249-253`, `ui/score.js:13, 21-22`, `docs/app.md:85-86`. Finders' full lists cover about 150 locations.
- **What:** Many comments explain code by its past ("used to", "historically", dated incidents, old bug numbers, "the old switcher was retired") instead of what it does now. Some are also wrong now. `ui/main.js:405` still mentions `storylight.exe --mcp`, which is retired. `ui/score.js:21` says "linearly onto a 0-175 hue window", but the ramp is piecewise and tops out at 172.
- **Scenario:** Readers re-investigate fixed problems or go looking for mechanisms that no longer exist. Examples: the `--mcp` pipe in uistate.rs, and the "mailbox" behind pathkey_of. main.rs:1576-1583 spends eight lines on a retired 2 s polling loop before it says what the drain does now.
- **Fix (recommendation):** Cut each comment down to the current behaviour and its reason. Where main.rs:1437-1441 justifies live code (the `--mcp` exit), keep one line of current reason. The history is already in commit messages. The rule itself is JW's ("comments describe current only") and is not written in CONTRIBUTING.md; adding it there would close that gap.
- **Verifier:** Each cited history line in main.rs, uistate.rs, catalog, ingest, library, metrics and the UI files was checked. The verifiers noted the rule lives in JW's memory, not CONTRIBUTING.
- Also covers XC-36, XC-38, XC-39 (the same comment-rule breach in the probed, idle-footprint and startup/Home files).

**XC-9 · stack vs pile: MCP parameters, MCP screen names and UI strings use 'stack' for what README says the code calls 'pile'** — naming-drift · CONFIRMED · found by R01, R05, R02 (×3)
- **Where:** `crates/mcp-proxy/tools.json:369` (also tools.json:21, 64, 159-174, 389, 394, 414; `app/src-tauri/src/mcp.rs:39, 217-296, 432`; `crates/library/src/lib.rs:40, 766-860`; `ui/library.js:904, 1122, 1665, 2055, 2058, 2062, 2392, 3022, 3058`; `ui/develop.js:1110, 1126`; `README.md:86-90`)
- **What:** README says to use **pile** in code, tests and MCP tools. Yet `update_pile` takes `stack_id` and `merge_stacks`, the ranking tool is `rank_stack`, removed frames are called "unstacked", `current_screen_type` returns `stack`, and `list_catalog_sheets` lists piles. The UI mixes the words inside one header ("Click to name this stack" next to "Dissolve pile"). Library types and commands also use "grouping", the legacy name README allows.
- **Scenario:** One tool call reads `update_pile {stack_id, merge_stacks}`. A builder searching for "pile" misses openGrouping and expandStack.
- **Fix (recommendation):** Use "pile" everywhere: `stack_id`→`pile_id`, `merge_stacks`→`merge_piles`, `rank_stack`→`rank_pile`, screen `stack`→`pile`, "unstacked"→"loose", and "this stack"→"this pile" in the UI. Update the skills in the same change.
- **Verifier:** The mismatches exist as cited. Rated LOW because every tool description glosses the term as "stack (pile)", so no wrong behaviour follows.

**XC-10 · The 0-4 score has three sets of band edges: letters, grid badge rounding and score.js colours** — naming-drift · CONFIRMED · found by U29, U33, S07 (×3)
- **Where:** `ui/score.js:27` (also `crates/grade/src/lib.rs:2, 20`, `ui/score.js:1, 8-10`, `crates/metrics/src/lib.rs:50-51`, `ui/library.js:1600-1612`, `ui/index.html:816-818`, `docs/DECISIONS-TO-REVIEW.md:462-465`, `README.md:146-149`)
- **What:** The letters break at 0.7, 1.5, 2.5 and 3.5. The grid badge uses `Math.round` and shows ⚠ only below 0.5. score.js anchors its hues at whole points, so a 2.5 (B) is yellow-green and a 3.5 (A) is not the A band's teal. DECISIONS:462 says score.js uses the same edges, which is false. score.js also says the maximum is 4.3, while Score clamps to 4.0, and the badge colours are hard-coded in index.html.
- **Scenario:** A frame at 0.6 is an F in get_frame_metrics, but the grid badge shows an orange "1". If someone moves the D edge in `BANDS`, the UI colours don't follow.
- **Fix (recommendation):** Derive the badge band and hue anchors from `storylight_grade::BANDS`, either exposed to the UI or written once in score.js with a test against the Rust table. Route `.q-badge` colours through SLScore, and fix the DECISIONS sentence.
- **Verifier:** Checked the hue anchors at score.js:27, BANDS at grade lib.rs:20, Math.round at library.js:1602-1612, the hard-coded colours at index.html:816-818, and the clamp at metrics lib.rs:72.

**XC-11 · lower_current_thread_priority is duplicated in library and pipeline, beside a third priority helper** — refactor · CONFIRMED · found by R01, R04, U01, P-C4 (×4)
- **Where:** `crates/library/src/lib.rs:398` (also `crates/pipeline/src/lib.rs:13-31`, `crates/library/src/lib.rs:383-392`, `app/src-tauri/src/main.rs:754`, `crates/pipeline/src/dcp.rs:635`)
- **What:** The BELOW_NORMAL helper exists word for word in two crates, a public copy in pipeline and a private one in library. Library also has a LOWEST variant whose SAFETY note points to the other copy. Chore priority policy has no single home. One finder also noted that the DCP warm-up runs at BELOW_NORMAL rather than "lowest", which is an estimate, not a measurement.
- **Scenario:** Someone switches chores to THREAD_MODE_BACKGROUND_BEGIN in one copy. The DCP warm-up and the shell's decode-ahead thread keep the old policy.
- **Fix (recommendation):** Put one set of helpers (`below_normal`, `lowest`, optionally `background`) in one leaf place, such as crates/metrics or a small platform module, and have every pool start_handler and thread use it.
- **Verifier:** Copies confirmed at library :398 and :383 and pipeline :19, with users at main.rs:754 and dcp.rs:635. Behaviour is identical today, so this is maintainability only.
- Also covers XC-37.

**XC-12 · Stale or wrong comments on the startup path (retired --mcp process and UI pipe, Phase 0 header, cover pick, schema version)** — naming-drift · CONFIRMED · found by S02, X05 (×2)
- **Where:** `app/src-tauri/src/main.rs:1644` (also `main.rs:1-3`, `:144-147`, `:1529-1533`, `crates/catalog/src/lib.rs:1080-1082`, `app/src-tauri/src/mcp.rs:1556, 1590`, `crates/library/src/lib.rs:128-132`, `ui/library.js:3582, 3594-3596, 3772-3776`, `app/src-tauri/src/uistate.rs:6-8`)
- **What:** main.rs:1644-1646 says screen state is served to `--mcp` processes over a named pipe, but it is read in-process. main.rs still opens with "Phase 0 shell". Two doc comments are merged onto CATALOG. The simulated error says "understands v10" while CURRENT_VERSION is 14. busy_timeout is justified by the retired second process. describe_collection's inline comment says the cover is "a third of the way in", but the code picks the earliest mtime.
- **Scenario:** A builder reading catalog lib.rs:1081 concludes busy_timeout is unnecessary now that `--mcp` is gone and removes it, although the examples still open the same file. Someone tuning the cover pick "fixes" the code to match the wrong comment.
- **Fix (recommendation):** Update or delete each comment. Move the CatalogState text onto CatalogState. Derive the simulated-error text from `schema::CURRENT_VERSION`.
- **Verifier:** Checked main.rs:1644-1646 against uistate.rs:1-8, the version mismatch against schema.rs:30, and the cover comment against code at library lib.rs:131-133.

**XC-13 · storylight-ingest has become the workspace's core crate (paths, atomic writes, media predicates, thumbnails, EXIF, panic guard); its name and docs say 'card import'** — refactor · CONFIRMED · found by U20, R01 (×2)
- **Where:** `crates/ingest/src/lib.rs:1` (also `:7`, `:29-82`, `:333-712`, `:1101-1150`, `crates/catalog/src/lib.rs:9-10, 350-351`, `crates/catalog/Cargo.toml:17`, `docs/architecture/ingest.md:6-7`, `ARCHITECTURE.md:65`, `crates/pipeline/examples/find_blown.rs`)
- **What:** Most uses of ingest by other crates have nothing to do with import: pathkey, write_atomic, the media predicates, thumbnail and preview decoders and their cache, read_exif, the panic filter, and the catalog row types. Pipeline cannot depend on ingest, so it keeps its own copies (exif_orientation, find_blown's RAW list).
- **Scenario:** A builder who needs the canonical path rules or the guarded raw decode in pipeline, or in a future export crate, hand-rolls a copy rather than pull in rayon and the card scan. That is how the duplicated orientation readers and extension lists arose (see XC-14, XC-16).
- **Fix (recommendation):** Split out a leaf crate (for example `storylight-files`) for pathkey, write_atomic, the extension lists and predicates, looks_like_raw, the panic filter, orientation and capture. Optionally split a `storylight-thumbs` crate. Move Settings, ImportRecord and GroupingPile into catalog. Update imports, re-exports, Cargo deps, ARCHITECTURE and ingest.md.
- **Verifier:** The crate docs describe card import only. Checked the crate's actual contents, catalog's dependency on ingest, and pipeline's own copies.

**XC-14 · EXIF orientations 2/4/5/7 are handled differently in thumbnail, preview, detector, CLI and shader, and only 1/3/6/8 are tested** — test-gap · CONFIRMED · found by X08, U30 (×2)
- **Where:** `crates/ingest/src/lib.rs:442` (also `:553`, `crates/library/src/subjects.rs:401, 447, 476, 501, 746`, `crates/cli/src/main.rs:683-688`, `crates/ingest/src/capture.rs:216`, `crates/pipeline/src/shaders/display.wgsl:324`, `crates/pipeline/src/lib.rs:2117`, `crates/vision/src/lib.rs:66`)
- **What:** The display shader, histogram and FrameGeometry handle all eight orientations, and capture.rs swaps stored dimensions for 5-8. The grid thumbnail, Develop's progressive preview, the face/person detector input and slcli handle only 3/6/8. The tests prove only that 1/3/6/8 round-trip.
- **Scenario:** A JPEG with orientation 5 gets a portrait tile slot but a landscape thumbnail. Develop shows a landscape preview, then jumps to the transposed portrait render. The detector sees a sideways image, tags the photo no-people, and lowers its rank.
- **Fix (recommendation):** One shared helper that applies all eight orientations, used by the thumbnail, preview, subjects and slcli. Add a test that it and `FrameGeometry::to_image` map the same corner to the same place for o in 1..=8.
- **Verifier:** The 3/6/8-only sites were checked at ingest :442-447 and :553-558, subjects :401-408 and :447-454, and cli :683-688. display.wgsl:324-333 handles 1..8.

**XC-16 · Raw-header poison guard exists in three copies; find_blown's comment says the app still needs it** — refactor · CONFIRMED · found by U37, U02 (×2)
- **Where:** `crates/pipeline/examples/find_blown.rs:42` (also `find_blown.rs:43-54, 180`, `crates/pipeline/src/lib.rs:1819-1835`, `crates/ingest/src/lib.rs:407-413`)
- **What:** The II/MM/ftyp check is copied byte for byte in find_blown, inline in Viewport::decode_raw, and as `ingest::looks_like_raw`. find_blown's doc says the app's decode sites still need the guard, which is stale, and find_blown runs the check twice per file.
- **Scenario:** Fixing the RAF magic (XC-3) in ingest only leaves decode_raw and find_blown refusing RAF, so Develop and import accept different files.
- **Fix (recommendation):** Keep one `pub fn looks_like_raw`. Pipeline is the natural home, since it calls rawler, or the leaf crate from XC-13. Call it from all three places, and delete the stale sentence and the second call.
- **Verifier:** The byte-identical check was found at all three sites, and the double call at find_blown.rs:180 and :54.

**XC-17 · Several tests drive a hand-written copy of the production path or pass in by hand what the real code computes** — test-gap · CONFIRMED · found by X08
- **Where:** `app/src-tauri/src/library_cmds.rs:1653` (also `library_cmds.rs:748, 826`, `app/src-tauri/src/tasks.rs:548, 706`, `app/src-tauri/src/main.rs:106, 1785`)
- **What:** (a) The grouping tests cluster the whole folder and filter afterwards. The command passes a skip set into `scan_collection_into`, which no test covers. (b) The red-band gate test loops over wait times it never uses and only calls the pure `gate_action`. The real `gate()` loop is untested. (c) The panicking-decode test builds the Inflight guard by hand instead of driving `decode_for_cache`.
- **Scenario:** A regression in scan_collection_into's skip, such as comparing the case-kept filename with the lowercased set, makes every incremental visit re-cluster placed photos, and every grouping test still passes.
- **Fix (recommendation):** Have the tests call the same scan → apply_stored → persist sequence through a function the command also uses. Test `gate()` with an injectable health source. Drop the unused loop variable or make the decision take the wait time.
- **Verifier:** Checked scan_all at :1653-1663 against the command's call at :761, the unused `_` at tasks.rs:706, and the hand-built guard at main.rs:1789-1790.

**XC-20 · A DNG's grid thumbnail and tone measure depend on which pass reached the frame first** — correctness · CONFIRMED · found by P03
- **Where:** `crates/ingest/src/lib.rs:423` (also `crates/library/src/lib.rs:1174`, `crates/library/src/analysis.rs:265, 309-315`, rawler-0.6.0 `src/decoders/dng.rs:103-123`)
- **What:** The grid and grouping scan use rawler's `extract_thumbnail_pixels`. For a DNG that returns the small IFD0 thumbnail, typically 256 px, which gets upscaled. Analysis uses `extract_preview_pixels`. Both write the shared 320 px cache, and tone is measured from whichever was cached first.
- **Scenario:** A DNG opened before the analysis chore reaches it gets a soft upscaled tile, and its tone is computed from that image. If the chore runs first, the tile is sharp and the tone differs.
- **Fix (recommendation):** Have thumbnail_jpeg_inner derive from `extract_preview_pixels` (or one shared small-preview path) so every pass uses the same source.
- **Verifier:** Confirmed rawler's DNG thumbnail path and the order-dependent cache read. CR3 is not affected.

**XC-21 · Two 'media' predicates with opposite video semantics: private is_media includes video, public is_media_path ('a photo') excludes it** — naming-drift · CONFIRMED · found by U20
- **Where:** `crates/ingest/src/lib.rs:64` (also `:81-83`, `:172`, `:242`, `:979`, `crates/library/src/lib.rs:100`)
- **What:** `is_media_path` covers photos only. The private `is_media(ext)` a few lines below also accepts mp4, mov and avi, and drives the card scan, device listing and stale-temp sweep. Library adds a third private `is_media(p)` that excludes video.
- **Scenario:** A builder who uses `is_media_path` in import code silently drops the card's videos. One who uses `is_media` in library code lets .mov files into decode paths.
- **Fix (recommendation):** Rename `is_media_path`→`is_photo_path`, and `is_media`→`is_card_media_ext` (or make it the documented "importable" predicate on a Path).
- **Verifier:** Checked both definitions and their callers, plus library's third variant. Nothing is wrong today, but the trap is real.

**XC-22 · Three different 'clipped highlight' lines, and stats_of repeats BLOWN_LUMA as a bare literal** — refactor · CONFIRMED · found by U28
- **Where:** `crates/library/src/blown.rs:16-19` (also `crates/library/src/lib.rs:1074`, `crates/library/src/tone.rs:48, 58-59`)
- **What:** blown.rs says BLOWN_LUMA is the same line clip_high uses, but stats_of hard-codes 251.0. tone's hi_clip uses a third definition: rounded luma of 250 or more, measured on a different image.
- **Scenario:** In Analysis, "Clipped highlights" and "blown" show different percentages for what the user reads as one thing. Changing BLOWN_LUMA leaves clip_high at 251.
- **Fix (recommendation):** Use `crate::blown::BLOWN_LUMA` in stats_of. Share one clip line with tone, or name the rows so the difference is explicit.
- **Verifier:** Confirmed the literal at lib.rs:1074 and tone's 250..255 count on the 320 px image.

**XC-23 · Examples still call the superseded render 'today' and base_tone 'new'** — comment-rule · CONFIRMED · found by U37
- **Where:** `crates/pipeline/examples/default_look.rs:1` (also `default_look.rs:134`, `lr_calibrate.rs:103-104, 182, 187, 273, 291, 297`, `thread_probe.rs:9-10, 148`, `render_smoke.rs:67, 82-83`)
- **What:** default_look calls the camera-matrix-plus-2.2 render "today", but commit 0d74819 replaced it with Adobe Standard plus base_tone. lr_calibrate does the same. thread_probe calls "everything on the window thread" today's design, although render.rs exists. render_smoke calls current params "new".
- **Scenario:** A reader running default_look takes the "today" variant to be Develop's current render.
- **Fix (recommendation):** Label each variant by what it is ("plain 2.2 gamma", "base look", "all on the window thread"). Add a base_tone variant to default_look, and drop "new".
- **Verifier:** Checked the cited lines and render.rs. Example code only, so LOW.

**XC-24 · photo / image / frame / shot: four words for one file, and README's rule ('the unit is an image') matches neither the code nor its own glossary** — naming-drift · CONFIRMED · found by R05
- **Where:** `README.md:102` (also `README.md:91-94`, `crates/catalog/src/schema.rs:677`, `crates/catalog/src/lib.rs:180-193`, `crates/library/src/lib.rs:28-37`, `app/src-tauri/src/mutations/develop.rs:29-31`, `app/src-tauri/src/library_cmds.rs:1211`, `crates/ingest/src/lib.rs:134`, `ui/library.js:1122-1125, 2056`)
- **What:** README says the code calls the unit an image, but its own glossary, the entries tree, recents and most UI strings say photo. History is scoped `image:`, the display struct is `Frame`, the MCP tools say frame, and ingest calls a file a `Shot`.
- **Scenario:** One grid card reads "12 images" and "12 photos". A history query has to know the scope prefix is `image:` while the recents kind is `photo`.
- **Fix (recommendation):** Recommendation, JW's call: make "photo" the one term and update README. Keep "frame" only as a documented cull-time synonym if JW wants it. At minimum, use one word on the card.
- **Verifier:** Checked README :92 and :102-103 and the card at library.js:1122/1125. The choice of term is JW's.

**XC-25 · 'dev' means both Develop and Developer mode in DOM ids and code, and hhmm() returns a full date-time** — naming-drift · CONFIRMED · found by S12
- **Where:** `ui/index.html:1385` (also `ui/index.html:1286, 1393-1398`, `ui/main.js:1129-1162`, `app/src-tauri/src/devtools.rs:176`)
- **What:** `#dev-tabs` and `.dev-section` belong to the Develop panel. `#dev-mode`, `#dev-repo` and `devSettings` belong to Developer mode. They share one id namespace. `hhmm()` formats `%Y-%m-%d %H:%M`.
- **Scenario:** A future `[id^=dev-]` selector for a Develop reset also catches the Developer-mode settings fields. A reader of `hhmm(t)` expects a time of day and gets a date.
- **Fix (recommendation):** Prefix the Developer-mode ids `devmode-` and rename `devSettings`→`devModeSettings`. Rename `hhmm`→`local_datetime`.
- **Verifier:** The ids and the format string were checked. No current selector collides.

**XC-27 · The UI files no longer match their headers: library.js holds Welcome and half of Develop, and main.js ('import + develop') is shell plus import** — refactor · CONFIRMED · found by R02
- **Where:** `ui/main.js:1` (also `ui/library.js:1-2, 224-308, 3104-3308, 3443-4054`, `ui/develop.js:1-2, 1084-1303`, typeof guards at `ui/main.js:377, 384, 1063, 1065`, `ui/develop.js:331`, `ui/library.js:2186`, tab wiring at `ui/main.js:443-445`, `ui/analysis.js:211`, `ui/library.js:4054`)
- **What:** main.js holds the shell, header, view switching, import and settings, not Develop. library.js (4054 lines) also holds Welcome, the keymap editor, and Develop's open, step and back sequence. Cross-file calls depend on `typeof` guards, and tab click handlers are assigned in three files, one overwriting another.
- **Scenario:** A builder searching develop.js for loadDevelopPhoto doesn't find it. A change to `tabs.develop.onclick` in main.js:443 has no effect, because analysis.js:211 replaces it.
- **Fix (recommendation):** Split by view: shell.js, import.js, welcome.js, library.js, and develop.js taking the open, step and back functions. Wire each tab once in its own file, and drop the guards the new order makes unnecessary.
- **Verifier:** Confirmed the overwrites and guards. One correction: develop.js loads after library.js (index.html:1409-1412), not before, but the claim still holds because the calls happen later at runtime.

**XC-28 · No stored blob records which build wrote it: params_version is always 1 and never read** — refactor · CONFIRMED · found by P-C1
- **Where:** `crates/catalog/src/lib.rs:2454` (also `:684`, `:2681-2683`, `app/src-tauri/src/main.rs:598`, `crates/catalog/src/xmp.rs:190-194, 222`, `crates/library/src/analysis.rs:50-54`)
- **What:** Both develop write paths hard-code params_version=1, and their ON CONFLICT branches don't update it. open_image ignores the value. `x:xmptk` appears only on fresh sidecars, and thumbnails and signatures carry no version.
- **Scenario:** A row seeded from a sidecar at version 2 keeps 2 after an older build rewrites its JSON. If an edit is lost in a round trip, nothing on disk shows which build did it.
- **Fix (recommendation):** Write one stamp (crate version plus commit) into the develop JSON, the XMP (`storylight:Writer`) and the analysis record. Either retire params_version or bump it on real format changes and read it.
- **Verifier:** Confirmed the hard-coded values, the unchanged ON CONFLICT column, and the ignored `_version`. No user-visible bug was traced.

**XC-29 · Comments in the path and file-I/O code narrate history; the DrainLock comment describes a race that no longer exists** — comment-rule · CONFIRMED · found by P-C2
- **Where:** `app/src-tauri/src/main.rs:165-167` (also `crates/ingest/src/lib.rs:32-37, 60-63, 165, 650-656, 894-895`, `crates/ingest/src/pathkey.rs:22-25, 29-32, 138-140`, `crates/library/src/lib.rs:95-97`)
- **What:** Besides more history comments (covered in XC-8), DrainLock says it prevents a race on a pid-based temp filename. write_atomic now adds a per-process counter, so that race is gone and the stated reason is stale.
- **Scenario:** A reader concludes DrainLock is no longer needed and removes it, although it still serialises the two drains' dirty and clean state on the same row.
- **Fix (recommendation):** Re-justify DrainLock by what it serialises now. Reduce the other comments to current behaviour.
- **Verifier:** Confirmed write_sidecar goes through write_atomic (xmp.rs:401) with the SEQ counter (ingest lib.rs:42). Rated LOW, not NIT, because of the deletion risk. Primary line corrected to main.rs:165.

**XC-30 · write_atomic renames without fsync, so after a power loss the XMP sidecar or analysis record can be zero-filled** — data-safety · PLAUSIBLE · found by X04, U20 (×2)
- **Where:** `crates/ingest/src/lib.rs:37` (also `:47`, `:907-911`, `crates/catalog/src/xmp.rs:384-401`, `crates/library/src/analysis.rs:232, 328`, `app/src-tauri/src/main.rs:1150, 1238`)
- **What:** write_atomic writes the temp file and renames it without `sync_all`. copy_to_temp in the import path does sync before its rename. If NTFS journals the rename but not the data, a crash shortly after could likely leave the real name pointing at zeroed data.
- **Scenario:** Hypothesis: power is cut seconds after a flag drain. An .xmp that held Lightroom's keywords and develop settings comes back zero-filled. The next merge fails, the garbage is backed up only if no .bak exists yet, and a fresh sidecar replaces it, losing the Lightroom-only metadata. Because the rows are no longer dirty, the catalog will not rewrite it.
- **Fix (recommendation):** Write the temp, call `sync_all`, then rename (optionally flush the directory). That costs one flush per sidecar on a debounced background thread.
- **Verifier:** The missing sync is confirmed by reading the code. Whether NTFS actually leaves zero-filled files after a power cut was not established and depends on the platform.

**XC-31 · Detector sessions, viewport textures and the decode cache stay resident at idle** — resource · PLAUSIBLE · found by P-C5
- **Where:** `crates/library/src/subjects.rs:358` (also `crates/pipeline/src/lib.rs:1544`, `ui/main.js:362`, `app/src-tauri/src/main.rs:58`)
- **What:** (a) Detector sessions live in a static map for the life of the process, and the ORT arena likely keeps much of its memory. (b) Leaving Develop only zero-sizes the viewport, so the working image, mips and Bayer plane stay in VRAM. (c) The decode cache (up to 3 entries, about 280 MB) is not cleared on minimise.
- **Scenario:** Estimated about 210-330 MB of VRAM held for a 45 MP raw after leaving Develop, plus about 280 MB of RAM if the app is minimised in Develop. The ORT residue after a subjects pass is unmeasured.
- **Fix (recommendation):** Drop the detectors after their chore finishes or after an idle timeout. Clear the decode cache on minimise. Do not clear the viewport on leaving Develop: keeping it lets the user return without a reopen (about 800 ms).
- **Verifier:** (a) Keeping one session pair per process is a recorded decision (DECISIONS-TO-REVIEW.md:617-625), and the 1.33 GB figure is whole-process peak, not the arena. (b) Mechanically confirmed, but it is a deliberate cache trade-off, not a leak. (c) Confirmed: nothing handles minimise. Magnitudes unmeasured.

### NIT

**XC-32 · Wrong, duplicated and orphaned doc comments on this path** — style · CONFIRMED · found by S03
- **Where:** `crates/library/src/lib.rs:130` (also `crates/library/src/lib.rs:870-873, 897-908`, `crates/catalog/src/lib.rs:1277-1278, 1333-1335, 2037-2042, 2242-2243`, `app/src-tauri/src/library_cmds.rs:1182-1183`)
- **What:** The cover comment says "a third of the way in", but the code picks the earliest mtime. Several doc comments sit on the wrong item, for example "Pick/reject flags…" over `set_decode_error`. One is duplicated, and the sharpness doc is two paragraphs merged. The collection_image_counts comment overlaps XC-7.
- **Scenario:** Rustdoc and hover text describe `set_decode_error` as returning flags.
- **Fix (recommendation):** Delete the orphaned lines and change the cover comment to "earliest-modified".
- **Verifier:** Each orphaned or stacked doc was checked at the cited lines.

**XC-33 · Small names that say something else: `phash` holds a dHash; the quick_check failure is logged as 'integrity_check'** — naming-drift · CONFIRMED · found by R03
- **Where:** `crates/library/src/lib.rs:627` (also `crates/library/src/lib.rs:36`, `crates/catalog/src/lib.rs:1069, 1157`, `app/src-tauri/src/library_cmds.rs:403`)
- **What:** `Frame.phash` is set from `sig.dhash`. The recovery log says "integrity_check", but the open runs `PRAGMA quick_check`.
- **Scenario:** Someone comparing hashes treats `phash` as a pHash. A reader of the log assumes a full integrity check ran.
- **Fix (recommendation):** Rename `phash`→`dhash`, after checking the UI's serde consumers. Change the log text to "failed quick_check".
- **Verifier:** Confirmed both, and noted `phash` is serialized and set in library_cmds.rs:403.

**XC-34 · Mixed Color/Colour spelling in user-visible strings** — naming-drift · CONFIRMED · found by U22
- **Where:** `ui/develop.js:23` (also `ui/develop.js:64, 67, 100, 299`, `ui/index.html:1346`)
- **What:** The tab says "Color" while its tooltip says "colours". The panel has "Colour strength" and "Colour profile". Settings says "color labels".
- **Scenario:** "Color" and "Colour profile" appear a few pixels apart on one Develop tab.
- **Fix (recommendation):** JW picks one spelling; apply it everywhere and note it in STYLE.md.
- **Verifier:** Checked each string at the cited lines.

**XC-35 · plural() exists, yet about a dozen counts still hand-roll the 's'** — refactor · CONFIRMED · found by R02
- **Where:** `ui/main.js:29` (also `ui/main.js:626, 632, 1273`, `ui/library.js:1247, 1249, 1407, 2056, 2223, 2322, 2543-2544, 2642, 3780-3782, 4004`)
- **What:** TODO #109 added `plural(n, word)`, but many counts still build their own ternary. Some use "image" and others "photo" for the same count (see XC-24).
- **Scenario:** Each copy is a place where the next wording change can bring back "1 photos".
- **Fix (recommendation):** Use `plural()` at every listed site except main.js:624, which is irregular (copy/copies). Pick one noun.
- **Verifier:** The hand-rolled ternaries and mixed nouns were checked at the cited lines.

### Already tracked, still true

- **XC-1 · Window-thread catalog writes wait on the writer mutex while the sidecar seed holds it for a whole folder parse** (HIGH, main-thread, found by S15, U12). Tracked as TODO #166(d). CONFIRMED. `seed_dir_from_sidecars` (crates/catalog/src/lib.rs:2601) holds the single writer mutex while it stats and parses every sidecar in the folder. It runs twice per open: from library_open and again from scan_now. Window-thread commands such as develop_save, record_recent_collection, record_recent_photo, keymap_set and ui_location_set block on that mutex. Estimated freeze: hundreds of ms on a warm SSD, seconds on a cold cache or external drive (not measured). #166(d) covers queuing these writes but not the lock held during file I/O. Near-term fix: parse into a Vec before taking `writer()`, and add the mutex wait to the ALLOWED reasons in sync_commands.rs.
- **XC-2 · `#[tauri::command(async)]` on a plain fn runs the blocking body on a tokio async worker, not the blocking pool, and CONTRIBUTING presents it as equivalent** (MED, main-thread, found by X01, S02, P01, P04 ×4). Tracked as CODE-REVIEW-FINDINGS #21 (one instance only). CONFIRMED. Also wrong: CONTRIBUTING.md:354-357 and the collection_image_counts doc. The ingest edit commands hold EVENT_EDITS across a card rescan on a worker. Fix: an `off_thread` helper around spawn_blocking, plus corrected docs.
- **XC-4 · Frame.epoch means mtime in scan results but EXIF capture time in read_piles; the UI uses it as the thumbnail cache-buster** (MED, correctness, found by S03). A regression of the CODE-REVIEW-FINDINGS #19 fix. CONFIRMED. A file rewritten in place keeps a stale immutable thumbnail for up to 7 days. Fix: add an explicit `mtime` to Frame and version thumbnails by it.
- **XC-5 · Directory listings stat every entry (sidecars included) with Path::is_file()/fs::metadata where DirEntry data is free on Windows** (MED, perf, found by P06). Tracked as CODE-REVIEW-FINDINGS #33, which covers the duplication side only. CONFIRMED. Estimated about 2 s of IO per Home visit with 10 large folders. Fix: one shared extension-first enumerator that uses DirEntry metadata.
- **XC-15 · Signature and analysis caches are never swept, and the cache-dir helper is copied five times with a '.' fallback** (LOW, resource, found by U28, U18 ×2). Tracked as TODO #50 (re-keying only; no sweep is tracked). CONFIRMED. The '.' fallback is theoretical on Windows. Fix: one `cache(kind)` helper, plus sweeps.
- **XC-18 · Hand-rolled path normalisers and basename helpers bypass pathkey (devtools::norm, library_cmds::pathkey_of, applog::base, ledger_path)** (LOW, refactor, found by R01). Tracked as CODE-REVIEW-FINDINGS #29 (display names only). CONFIRMED. The pause-key mismatch scenario remains a hypothesis.
- **XC-19 · main.rs has outgrown its name and role: AppState holds only the render handle, and develop model, Claude setup, thumb and sidecar code share one 2k-line file** (LOW, naming-drift, found by U13). Tracked as CODE-REVIEW-FINDINGS #35, #36 and TODO #84. CONFIRMED.
