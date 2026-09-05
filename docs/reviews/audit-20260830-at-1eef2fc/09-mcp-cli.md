## MCP, relay, CLI and export (MCP)

This area covers the in-app MCP server (`app/src-tauri/src/mcp.rs`), the stdio relay `storylight-mcp` (`crates/mcp-proxy`) with its `tools.json` tool list, the contact-sheet renderer (`crates/library/src/sheet.rs`), the `slcli` command-line tool (`crates/cli`), and the skills and docs that tell an assistant how to use them. The tools work in normal use, but four problems should be fixed first. `render_frames` can overwrite camera originals (MCP-1, listed under "Already tracked" because it partly overlaps TODO #55(c)). On Windows, flag lookups in `list_frames`, `get_frame_metrics` and sampled sheets always miss, so assistants see no picks or rejects (MCP-2). `get_sheet` panics on an empty page, and the relay then replays the request and wrongly reports the app as down (MCP-4). The MCP named pipe can be squatted by another local account (MCP-15). Beyond those, much of the model-facing text (tool descriptions, skills, comments) describes an older surface (MCP-3, MCP-12, MCP-17).

### HIGH

**MCP-2 · Flag lookups use to_ascii_lowercase on backslash-joined paths, so list_frames, get_frame_metrics and sampled sheets never see flags** — correctness · CONFIRMED · found by U19, U14, S11 (×3)
- **Where:** `app/src-tauri/src/mcp.rs:991` (plus `mcp.rs:902`, `mcp.rs:742-746`, `mcp.rs:356-360`, `mcp.rs:663-672`, `crates/ingest/src/pathkey.rs:161`)
- **What:** `flags_under` returns keys in `pathkey::canon` form (lowercase, forward slashes). `list_frames`, `get_frame_metrics` and the Frames and Sample modes of `get_sheet` build paths with `Path::join` or `read_dir`. On Windows those paths contain a backslash (`C:/x/Shoot\a.cr3`). The lookup only lowercases the path, so it never matches a key. In `get_sheet`, `pathkey::parent()` of such a path also returns the collection's parent folder. Stack mode and `rank_stack` work, because pile paths are built with `pathkey::join`.
- **Scenario:** The user picks 12 frames. `list_frames {flag:'pick'}` reports "0 flagged pick frame(s)" and every row shows `-`. `get_frame_metrics` shows `flag: -`. Sampled sheets draw no PICK or REJECT marks. An assistant may re-flag frames or re-cull frames that were already rejected. The catalog flags themselves are correct.
- **Fix (recommendation):** Look up with `pathkey::canon` / `key_from_path` everywhere (the tags lookup on the next line already does this). Build paths with `pathkey::join`. In `get_sheet`, take the directory from the collection, not from `parent(paths[0])`. Add a test that flags a frame and then filters `list_frames` by flag (see MCP-28).
- **Verifier:** Reproduces on Windows by code trace through `collection_media`, `frame_file` and `flags_under`. Not reachable on Unix. No test covers these paths. HIGH, not CRITICAL, because nothing is lost.

### MED

**MCP-4 · get_sheet panics on an empty page, killing the MCP connection; the relay then replays it and reports 'app is down'** — error-handling · CONFIRMED · found by X03, U14, S11, X04, P-C6 (×5)
- **Where:** `app/src-tauri/src/mcp.rs:742` (plus `mcp.rs:686-690`, `mcp.rs:699-716`, `mcp.rs:1609-1635`, `crates/mcp-proxy/src/main.rs:139-154`, `crates/mcp-proxy/src/main.rs:411-422`)
- **What:** In Stack and Frames modes, an offset at or past the end, or an empty `filenames` list, leaves `paths` empty, and `paths[0]` panics. Only Sample mode checks for an empty page. `serve_conn` has no `catch_unwind`, so the connection thread dies and the pipe closes. The relay's `forward()` treats the EOF as a stale handle, reconnects and sends the same line again. That panics a second time, and the client is told the app is down.
- **Scenario:** `get_sheet {stack_id, offset: 40}` on a 30-frame stack, or `filenames: []`. The thread panics twice and the session receives "Storylight is not running" while the app is open. The model tells the user to start an app that is already running.
- **Fix (recommendation):** Return "offset is past the end" for an empty page in every mode. Wrap `respond()` in `catch_unwind` in `serve_conn` and reply with a JSON-RPC error. In the relay, retry only when the write failed (see MCP-36).
- **Verifier:** Confirmed the empty-page paths at 690 and 704, the missing `catch_unwind`, no `panic=abort` profile, and the relay resending after EOF. The app survives, and no catalog lock is held at 742.
- Also covers MCP-41.

**MCP-6 · Tag maps load and derive tags for a collection's whole subtree, with a file stat and a JSON read per photo** — perf · CONFIRMED · found by S07, U14, S11 (×3)
- **Where:** `app/src-tauri/src/mcp.rs:978` (plus `mcp.rs:514-519`, `mcp.rs:563-565`, `mcp.rs:581-595`, `crates/library/src/tags.rs:79`, `crates/library/src/analysis.rs:214`, `crates/mcp-proxy/tools.json:231`)
- **What:** `list_frames` and `list_capture_times` build their tag map from `cat.analysis_under(&dir)`, which returns every photo under the folder, subfolders included. Each row goes through `tags_for`, which stats the source photo and reads its analysis-record JSON. The listing then shows only the folder's direct files. `search_by_tag` with no collection does this for the whole catalog, deriving every tag kind even when the wanted tag is a camera or develop tag.
- **Scenario:** `list_frames` on a parent collection such as `E:/Photography/2025` with 20k photos below it and 30 loose files does 20k stats and 20k small file reads to show 30 rows: estimated 2-10 s warm on SSD, much longer on a spun-down external drive. The description says "Fast - catalog only". A whole-catalog `search_by_tag` over 50k photos is an estimated 5-25 s.
- **Fix (recommendation):** Derive tags only for the rows shown, or filter `analysis_under` to direct children. In `search_by_tag`, filter on the cheap EXIF and stats tags first, and read subject records only when the wanted tag is a subject tag.
- **Verifier:** `analysis_under` is a prefix range scan with no direct-children filter. `FrameTags::stored` stats the file and reads the record. Nested collections exist (DECISIONS 2026-08-23). Runs on the mcp-conn thread, not the UI, so MED.

**MCP-9 · MCP list_capture_times runs rawler on every file with no header guard, synchronously and outside the HEAVY gate** — error-handling · CONFIRMED · found by U14, X03 (×2)
- **Where:** `app/src-tauri/src/mcp.rs:508` (plus `crates/ingest/src/capture.rs:80-86`, `capture.rs:110-146`, `capture.rs:192-198`, `mcp.rs:1293-1296`, `crates/library/src/lib.rs:532`)
- **What:** `times_of` → `capture_time` → `capture_time_rawler` runs rawler's decoder and metadata read on every media file in the collection. Unlike `raw_metadata`, it has no `looks_like_raw` check, although the code's own #127 comment says this call sequence can trigger a multi-GB allocation that aborts the process. The tool is not in the HEAVY list. `load_captures`, the other caller of this path, has no callers.
- **Scenario:** `list_capture_times` on a collection holding a zeroed-header CR2 may, by the code's own #127 analysis, abort the app. On a healthy 4000-frame CR3 collection it does about 4000 header parses, an estimated 20-80 s of normal-priority CPU and disk, although the catalog already stores `captured_at`.
- **Fix (recommendation):** Put the `looks_like_raw` check inside `capture_time_rawler` and `capture_offset`, or route them through `raw_metadata`. Read `captured_at` from the catalog. Add the tool to HEAVY if a re-read is still needed. Delete `load_captures`.
- **Verifier:** The unguarded path is confirmed. The abort was not proven end to end (the #127 crash was in `decode_file`), but the code's own comment treats this path as unsafe. HEAVY is documented as covering image decoding only, so leaving out a header parse is arguable.

**MCP-10 · MCP update_frame's sequence_id promises chaining that nothing reads** — naming-drift · CONFIRMED · found by S11, R01 (×2)
- **Where:** `crates/mcp-proxy/tools.json:310` (plus `crates/catalog/src/lib.rs:369-379`, `catalog/src/lib.rs:248-256`, `app/src-tauri/src/mcp.rs:1243`, `mcp.rs:1443`, `app/src-tauri/src/mutations/flag.rs:52-64`, `docs/building-mcp-tools.md:99-102`, `docs/app.md:243-244`)
- **What:** `update_frame` invites the assistant to pass `sequence_id` "to chain related changes onto one sequence". The id goes through `flag/set` into `CatalogTx::set_flag`, which discards it (`let _ = (actor, seq)`). It is not stored in history or used for undo grouping. The `SeqId` doc names fan-out, completion and cancellation layers that do not exist. `docs/building-mcp-tools.md` says the id exists "so writes can chain and be undone together".
- **Scenario:** An assistant flags 12 frames in three `update_frame` calls sharing one `sequence_id` and tells the user one undo reverts the batch. Each call is its own undo step, so two thirds of the change stays.
- **Fix (recommendation):** Until something consumes it, drop `sequence_id` from tools.json and the reply text, or say it is only echoed. Remove the unused `actor, seq` parameters from `CatalogTx::set_flag` / `Catalog::set_flag`. Mark `SeqId` as reserved.
- **Verifier:** Traced from tools.json through `flag.rs:53` to the discard at `catalog/lib.rs:379`. One correction: `flag::set` does use `actor` for the history label. Only inside `set_flag` are both parameters dead.

**MCP-12 · storylight SKILL.md still says there is no faces model and that acceptability is sharpness-only** — docs-drift · CONFIRMED · found by S11, R04 (×2)
- **Where:** `skills/storylight/SKILL.md:72` (plus `SKILL.md:27-28`, `SKILL.md:44-46`, `SKILL.md:76-78`, `SKILL.md:89`)
- **What:** Step 2 says the score can't see people "(no faces model yet)". Step 3 says the acceptability grade "is sharpness-only". Line 27 says "sharpness and blown highlights". All three are out of date: the RT-DETR and YuNet subject passes feed acceptability (`crates/library/src/lib.rs:1412-1470`), and face light caps the rank's exposure term (`lib.rs:1336-1339`). The skill also contradicts itself and its own `get_frame_analysis` row.
- **Scenario:** An assistant culling a portrait shoot sees a finalist grade D. The skill says the grade is sharpness-only, so it checks focus with `get_crop`. The real issue is "face-darker-than-background", which the crop won't show, so it overrules a correct exposure warning.
- **Fix (recommendation):** Say acceptability is the weakest of sharpness, blown area, and the main person's and face's light and sharpness. Say the rank's exposure term is capped by person and face light. List what the scores still can't see (expression, gesture, closed eyes). Point to `get_frame_analysis` for the reason behind a grade.
- **Verifier:** All quoted text found at the cited lines; checked against `issues_of` and `subject_light_score` in `crates/library/src/lib.rs`.

**MCP-13 · render_frames: a relative out_dir resolves against the app's working directory, not the caller's, and the reply prints it relative** — correctness · CONFIRMED · found by S11
- **Where:** `app/src-tauri/src/mcp.rs:1107` (plus `crates/mcp-proxy/tools.json:277`, `skills/storylight-photo-album/SKILL.md:42-43`)
- **What:** The relay forwards `out_dir` verbatim, and the app resolves it against its own working directory, which the MCP caller does not know. A relative path therefore writes somewhere else, and the reply echoes it relative, although tools.json promises "the reply lists the absolute paths".
- **Scenario:** Following the album skill, an assistant in `C:/Users/jw/albums/june` passes `out_dir: 'images'`. The JPEGs go into an `images` folder under wherever `storylight.exe` was launched. The reply says "into images". The assistant builds `index.html` in its own folder and publishes an album with every image missing.
- **Fix (recommendation):** Reject a relative `out_dir` with a clear message, or canonicalize it and print absolute paths. Say "absolute" in the schema description and the skills.
- **Verifier:** `PathBuf::from(d)` with no `is_absolute` check or canonicalize; the reply prints the path as given. That a model would miss the misplaced files is an inference; the path behaviour is certain.

**MCP-15 · MCP named pipe can be squatted: no FILE_FLAG_FIRST_PIPE_INSTANCE, default DACL, relay never checks who serves it** — security · CONFIRMED · found by P-C4, U14, S11, X05 (×4)
- **Where:** `app/src-tauri/src/mcp.rs:1569` (plus `mcp.rs:1573`, `mcp.rs:1580-1600`, `mcp.rs:1609-1630`, `crates/mcp-proxy/src/main.rs:99-120`)
- **What:** `serve_pipe` creates `\\.\pipe\storylight-mcp` with `PIPE_UNLIMITED_INSTANCES`, no security attributes (default DACL, which gives Everyone read) and no `FILE_FLAG_FIRST_PIPE_INSTANCE`. If another process created the name first, the app silently becomes another instance of that pipe, or, if refused, logs and retries every 5 s forever. The relay opens whatever answers and never checks the server's process, user or path. Secondary: each connection gets its own thread, which blocks forever in `reader.lines()` with no line-length cap or idle timeout, so read-only clients (allowed by the default DACL) can pin threads.
- **Scenario:** Precondition: code running under another local account (shared PC, or low-privilege malware) creates the pipe name before Storylight starts. JW's Claude session spawns the relay, which connects to the squatter. The squatter sees every tool call and returns forged tool text, which is prompt injection into a session with shell access. If the squatter allows only one instance, MCP goes dark instead.
- **Fix (recommendation):** Create the first instance with `FILE_FLAG_FIRST_PIPE_INSTANCE` and a DACL granting only the current user's SID. Fail loudly in the log and health panel if the name is taken. In the relay, check via `GetNamedPipeServerProcessId` that the server is a `storylight.exe` owned by the same user. Cap line length and drop idle connections.
- **Verifier:** Code matches: no first-instance flag, no security attributes, no server check anywhere in the tree. `PIPE_REJECT_REMOTE_CLIENTS` blocks only remote clients. MED, not HIGH: the attacker needs code on the PC under a different account, and this is a single-user machine. Not tested end to end.
- Also covers MCP-16 (rated PLAUSIBLE there because it was not tested on a machine).

### LOW

**MCP-17 · Stale comments: references to a UI pipe that no longer exists, a 'catalog-read-only' server, and current_screen's pipe and app-down claims** — naming-drift · CONFIRMED · found by S11, U14, U25, R05, P-C4 (×5)
- **Where:** `app/src-tauri/src/mcp.rs:1556` (plus `mcp.rs:1589-1591`, `mcp.rs:41-47`, `mcp.rs:1063-1066`, `mcp.rs:213-215`, `app/src-tauri/src/main.rs:1644-1646`, `app/src-tauri/src/uistate.rs:6-8`, `ui/main.js:404-405`, `crates/catalog/src/lib.rs:1080-1082`; history-narrating comments at `mcp.rs:445`, `:845`, `:977`, `:1080`, `docs/design/task-system.md:567-571, 605-607`)
- **What:** `mcp.rs:1556` and `1589` point at "uistate.rs" and "the UI pipe", but `uistate.rs` is now a 14-line cell with no pipe. The `current_screen` doc says the answer "comes off a live pipe" and that "the app isn't running" is a normal answer; the body reads in-process state. `render_frames`' doc claims a "catalog-read-only stance" while the server now writes flags, piles and history. `main.rs:1644`, `ui/main.js:405` and `catalog/lib.rs:1081` still describe a retired `storylight.exe --mcp` process (rejected at `main.rs:1442-1446`). `uistate.rs:6-8` and several other comments narrate history, against the comment rule. The comment at 1589 also overstates: every `ConnectNamedPipe` error is ignored, not only `ERROR_PIPE_CONNECTED`. The `update_pile` "one undo step" doc is ambiguous rather than clearly wrong.
- **Scenario:** A builder reading `main.js:405` or `mcp.rs:1556` goes looking for a pipe server that does not exist. Another reasons from "read-only stance" that the server needs no write-path care.
- **Fix (recommendation):** Rewrite these comments for the current design: in-process screen cell, in-app MCP server, writes through bus requests, slcli as the second catalog opener. Drop the history narration.
- **Verifier:** All cited lines checked against current code. LOW: misleading, but no bug.
- Also covers MCP-39 and MCP-53.

**MCP-18 · Two definitions of 'drifted': MCP list_capture_times uses 2 s and no classifier; classify_drift serves only an example** — naming-drift · CONFIRMED · found by U36, U21, U32 (×3)
- **Where:** `crates/ingest/examples/capture_times.rs:55` (plus `app/src-tauri/src/mcp.rs:507-509`, `mcp.rs:531`, `mcp.rs:546-551`, `crates/ingest/src/capture.rs:45`, `capture.rs:656`, `capture.rs:674`, `crates/mcp-proxy/tools.json:39`)
- **What:** `capture::classify_drift` (60 s agreement, hour-offset rule) is used only by an example and a test. The MCP tool counts a frame as drifted when the mtime and EXIF differ by more than 2 s, prints raw seconds with no copy-vs-clock label, and then says "a drift here is what a wrong date on the tile looks like".
- **Scenario:** On the Safari collection the tool reports 1547 frames whose mtime disagrees with EXIF; the classifier calls them correct one-hour clock offsets. In-camera HDR DNGs written 3 s after the shutter also count as drift. An assistant is steered toward "fixing" mtimes that are fine.
- **Fix (recommendation):** Use `classify_drift` for the count and per-row label, and drop `FileTimes::drifted(tolerance)` or make it delegate.
- **Verifier:** Confirmed the 2 s threshold at `mcp.rs:509` and that `classify_drift` has no production caller.

**MCP-19 · claude_code_setup overwrites its backup on every run and does an unguarded read-modify-write of ~/.claude.json** — data-safety · CONFIRMED · found by U13, X05 (×2)
- **Where:** `app/src-tauri/src/main.rs:1215` (plus `main.rs:1199-1240`)
- **What:** The comment promises a backup "before the first modification", but `~/.claude.json.storylight-bak` is rewritten on every Setup click, so after a second click it holds the already-modified file. The read and the atomic write have no re-read or mtime check, so a Claude Code write in between is lost. Keys are also re-sorted (cosmetic).
- **Scenario:** The user clicks Setup again after an update; the pre-Storylight original is gone. A Claude session saving state in the few-millisecond window (estimated) has that write reverted.
- **Fix (recommendation):** Write the backup only if none exists, or timestamp it. Re-check the file just before the rename and retry if it changed.
- **Verifier:** Unconditional backup write at 1214-1215 and no concurrency check confirmed. The race window is small.

**MCP-20 · Bus-request timeouts are reported as failures although the write may still land; create_pile can create the pile and then fail on the name** — error-handling · CONFIRMED · found by U14, S11 (×2)
- **Where:** `app/src-tauri/src/mcp.rs:145` (plus `mcp.rs:197-210`, `mcp.rs:270-272`, `mcp.rs:1211`, `crates/bus/src/lib.rs:220-233`, `crates/mcp-proxy/tools.json:336`)
- **What:** `bus().call(…, 30 s)` only stops waiting; the queued request still applies later. The tool reports the timeout as an error. `create_pile` sends `pile/update` then `pile/name`, so an error from the second arrives after the pile already exists.
- **Scenario:** The catalog writer is busy for more than 30 s; `create_pile` reports an error, the assistant retries, and both requests eventually apply, creating two piles. Or naming fails after creation and a retry makes a duplicate.
- **Fix (recommendation):** On timeout, say the change may still apply and to check `list_catalog_sheets` before retrying. In `create_pile`, report the created stack id even when naming fails.
- **Verifier:** `PendingReply::wait` does not withdraw the request; ordering in `create_pile` confirmed. Retry duplication needs a writer held over 30 s, which is rare.

**MCP-21 · update_pile membership arithmetic is case-sensitive: removing or adding with a different filename case is a silent no-op or a duplicate** — correctness · CONFIRMED · found by U14, S11 (×2)
- **Where:** `app/src-tauri/src/mcp.rs:255` (plus `mcp.rs:178-189`, `mcp.rs:238`, `mcp.rs:256`, `mcp.rs:625`)
- **What:** Membership uses exact string comparison on caller names, while `frame_file` validates them case-insensitively (NTFS), so a case mismatch passes validation and then matches nothing.
- **Scenario:** The pile stores `IMG_0001.CR3`; `update_pile {remove_filenames:['img_0001.cr3']}` removes nothing and replies "now 5 frame(s) (was 5)" with no error. An add in a different case inflates the reported count and rewrites the stored filename to the caller's spelling.
- **Fix (recommendation):** Resolve every caller name to its on-disk spelling before the set arithmetic, and error when a remove names a frame not in the pile.
- **Verifier:** Remove case confirmed. Correction on add: no duplicate member row results (`photo_id` keys on the canon path), but the reply count is inflated and `photos.filename` is overwritten with the caller's spelling.

**MCP-22 · MCP undo reply says '(0 photo(s))' for non-flag steps and calls pile, order and develop conflicts 'photos'** — correctness · CONFIRMED · found by U14, S09 (×2)
- **Where:** `app/src-tauri/src/mcp.rs:307` (plus `mcp.rs:305-312`, `app/src-tauri/src/mutations/history.rs:73-92`)
- **What:** The reply counts `reply.changes`, which only flag steps include. The conflict text lists `paths` as "photos", but for other topics those are pile keys, order keys, collection paths or develop setting names.
- **Scenario:** Undoing "Merge 3 piles" replies "(0 photo(s))", which suggests nothing happened, so the assistant may undo again and reverse an unrelated step. A develop conflict reads `Photos: ["exposure"]`.
- **Fix (recommendation):** Word the reply by effect (frames, collection, develop settings), and give the conflict field a neutral name with a per-topic description.
- **Verifier:** Only `Effect::Flags` includes `changes`; conflict `paths` contents per topic confirmed in `history.rs`.

**MCP-23 · slcli keeps its own EXIF, orientation, extension and path-key code, which has drifted from the shared ingest helpers** — refactor · CONFIRMED · found by S11, U32 (×2)
- **Where:** `crates/cli/src/main.rs:183` (plus `cli/src/main.rs:156-196`, `:273`, `:383-390`, `:587-641`, `:644-649`, `:691-698`, `:714-847`, `docs/slcli.md:3-4`, `docs/DECISIONS-TO-REVIEW.md:160`)
- **What:** `capture_time`, `exif_orientation`, `raw_extra`, the extension checks and `normalize_path` re-implement ingest helpers and have drifted. `raw_extra` reads only `iso_speed_ratings` (ingest falls back to `iso_speed`); `capture_time` skips DateTimeDigitized and the cross-reader fallback. slcli now depends on ingest, but lines 383-390 still match extensions by hand, and DECISIONS-TO-REVIEW:160 still says it does not depend on ingest. slcli also has its own sheet renderer, and `docs/slcli.md` overstates that it "shares the same Rust core crates".
- **Scenario:** A raw that records ISO only in ISOSpeed gets no ISO; EV then assumes ISO 100, and an auto-ISO bracket collapses to one EV and is not detected. The app's readers handle that file.
- **Fix (recommendation):** Build `Shot` from `capture::read_exif`, `capture_time` and `orientation_of`; use `is_media_path` / `is_raw_path` and `pathkey::canon`. Update the DECISIONS entry. (The rawler guard gap is separate: MCP-11.)
- **Verifier:** ISO divergence at 183, missing DateTimeDigitized at 591, hand-written extension checks at 385-389 and the stale DECISIONS line confirmed.

**MCP-24 · Relay sends tools/list_changed only after a fallback, not after reconnecting to a restarted app** — ux · CONFIRMED · found by U32, S11 (×2)
- **Where:** `crates/mcp-proxy/src/main.rs:403` (plus `main.rs:139-153`, `main.rs:350-352`, `main.rs:410-412`, `docs/building-mcp-tools.md:107-123`, `app/src-tauri/src/main.rs:1274`, `app/src-tauri/src/devtools.rs:1356`)
- **What:** `owes_refresh` is set only when `tools/list` was answered from the fallback. When the app restarts between calls, the relay reconnects silently and never tells the client, though a restart (new build, dev mode toggled) is exactly when the list changes. The `dev_settings_save` comment claims sessions see the change on their next call.
- **Scenario:** JW restarts the app on a build that adds a tool; the connected session never sees it, which is why the authoring doc sends authors to the CLI one-shot mode.
- **Fix (recommendation):** Set `owes_refresh` whenever `forward()` replaces a connection.
- **Verifier:** Confirmed the flag is set only in the fallback branch and the reconnect path is silent.

**MCP-25 · MCP tool nouns drift: list_catalog_sheets lists stacks, and one resource is called both 'stack' and 'pile'; README calls the pile tools 'not built'** — naming-drift · CONFIRMED · found by R04, R03 (×2)
- **Where:** `crates/mcp-proxy/tools.json:21` (plus `tools.json:159`, `tools.json:335-413`, `README.md:84-88`, `README.md:381-383`)
- **What:** README's convention is that the noun names the resource, yet `list_catalog_sheets` returns stacks. The same resource is `stack` in `rank_stack` and `stack_id`, and `pile` in `create_pile` / `update_pile` / `delete_pile`, which also take `stack_id`. README:381-383 still calls the pile tools "not built".
- **Scenario:** A model looking for a stack list doesn't find `list_stacks` or `list_piles`; a model calling `update_pile` guesses `pile_id` and fails validation. A builder thinks the pile tools are still to come.
- **Fix (recommendation):** Pick one noun (README says code standardizes on "pile") and rename, e.g. `list_catalog_sheets` → `list_piles`, keeping old names as aliases for a release if needed. Fix README:381-383.
- **Verifier:** Names and README text confirmed; pile tools are implemented at `mcp.rs:191-280`.

**MCP-26 · get_sheet allows a sheet of about 60 MP (about 190 MB RGB) for a consumer that downsamples to 1.15 MP** — perf · CONFIRMED · found by S11
- **Where:** `app/src-tauri/src/mcp.rs:1338` (plus `mcp.rs:650`, `mcp.rs:676`, `crates/library/src/sheet.rs:50-61`)
- **What:** `tile` (max 1024) and `count` (max 60) are clamped separately but their product is not.
- **Scenario:** `get_sheet {count:60, tile:1024}` builds about 5,120 x 12,288 px (estimated 63 MP, 189 MB RGB8) in the app process, base64s tens of MB through the pipe, and the vision model shrinks it to about 1.15 MP.
- **Fix (recommendation):** Clamp `tile` so the sheet stays under a pixel budget (8-12 MP) and say so in the key.
- **Verifier:** Clamps and `default_cols(60)=5` confirmed. Needs an explicit maximal request; defaults are 420/30.

**MCP-27 · list_frames treats an unrecognised flag value as 'any' and returns every frame** — correctness · CONFIRMED · found by U32
- **Where:** `app/src-tauri/src/mcp.rs:1389` (plus `mcp.rs:1385-1389`, `mcp.rs:1468-1480`, `crates/mcp-proxy/tools.json:239-241`)
- **What:** Any unknown flag value maps to no filter, with no error. `update_frame` rejects unknown flags. The schema is free text with no enum.
- **Scenario:** `list_frames {flag:'picks'}` returns the whole collection, which looks like a filtered list; a follow-up `render_frames` on "the picks" acts on every frame.
- **Fix (recommendation):** Return a tool error for an unknown flag and add `enum: [pick, reject, unflagged, any]`.
- **Verifier:** `_ => None` arm and the schema confirmed.

**MCP-28 · The dispatch test is vacuous for dev_ tools, and no test covers flag lookups in the MCP listings** — test-gap · CONFIRMED · found by S11
- **Where:** `app/src-tauri/src/mcp.rs:1649` (plus `app/src-tauri/src/devtools.rs:1352-1358`, `devtools.rs:1380`)
- **What:** `every_listed_tool_is_dispatched` runs with dev mode off, and `devtools::call` returns "dev mode is off" before matching, so a dev_ entry with a typo or no handler still passes. No test flags a frame and reads it back through `list_frames`, `get_frame_metrics` or a sampled sheet, which is how MCP-2 shipped.
- **Scenario:** A new dev_ tool in tools.json with no handler arm passes the test and returns "Unknown dev tool" in use.
- **Fix (recommendation):** Turn dev mode on for the dev_ pass and assert no "Unknown dev tool". Add a `list_frames {flag:'pick'}` round-trip after `update_frame`.
- **Verifier:** The test iterates all 14 dev_ entries and never reaches the 1380 arm; no flag round-trip test exists.

**MCP-29 · frame_file accepts any file, not only media, so update_frame can write a flag row for a sidecar or other non-photo** — correctness · CONFIRMED · found by U14
- **Where:** `app/src-tauri/src/mcp.rs:356` (plus `mcp.rs:1193-1203`, `app/src-tauri/src/mutations/flag.rs:91`)
- **What:** `frame_file` checks only that the name is bare and exists. The comment at 1193 promises "a typo never writes an orphan flag row", but a non-media name resolves and `flag::set` upserts a `photos` row with `xmp_dirty` set.
- **Scenario:** `update_frame {filenames:['IMG_1.xmp'], updates:{flag:'pick'}}` succeeds and adds a junk "photo" that inflates frame counts. Likewise `get_crop` or `create_pile` on `desktop.ini`.
- **Fix (recommendation):** Require `storylight_ingest::is_media_path` in `frame_file`.
- **Verifier:** Junk row confirmed. The finding's sidecar-race hypothesis is refuted: `xmp::owns_sidecar` returns false for `IMG_1.xmp` when `IMG_1.CR3` exists, so the drain does not write for that row.

**MCP-30 · Duplicated helpers inside mcp.rs and across crates** — refactor · CONFIRMED · found by U14
- **Where:** `app/src-tauri/src/mcp.rs:497` (plus `mcp.rs:663`, `:824`, `:900`, `:1090`, `:1383`, `:1459`, `:345`, `:876`, `:1220`, `:1042`, `crates/library/src/lib.rs:1523`, `crates/library/src/presenter.rs:932`, `crates/ingest/src/lib.rs:500`)
- **What:** `list_capture_times` copies `collection_media` inline. The "acceptability = min issue score, 4.0 if none" fold appears five times. Flag parsing is written twice, and flag-to-word mapping twice with different words for 0 (`-` vs `unflagged`). `grade_histogram` hard-codes band labels and `rank_stack` hard-codes the `RANK_W_*` weights as text.
- **Scenario:** A band edge or rank weight changes and the histogram labels and rank legend keep printing the old numbers; a fix to one acceptability fold misses the other four.
- **Fix (recommendation):** Add `storylight_library::acceptability(&issues)`, one `parse_flag`, one `flag_word`; have `list_capture_times` call `collection_media`; generate band and weight text from the constants.
- **Verifier:** All duplicates confirmed except the `get_crop` side recompute, which was not checked.

**MCP-31 · search_by_tag scoped to a collection also searches its subfolder collections** — correctness · CONFIRMED · found by U14
- **Where:** `app/src-tauri/src/mcp.rs:581` (plus `mcp.rs:568`, `crates/catalog/src/lib.rs:1760-1777`)
- **What:** The doc says "Scoped to one collection", but `analysis_under` uses a prefix range over the whole subtree, while `list_collections` and `list_frames` deliberately count only a folder's own photos.
- **Scenario:** `search_by_tag {collection_id:<'2025'>, tag:'night'}` reports 312 photos including the nested "Aruba" collection, while `list_frames` for the same id lists 30; the assistant attributes Aruba frames to "2025".
- **Fix (recommendation):** Filter to direct children to match `list_frames`, or state in the reply and description that subfolders are included.
- **Verifier:** Prefix range in `analysis_under` confirmed.

**MCP-32 · slcli copies the whole .lrcat to a fixed temp name on every run and never deletes it** — resource · CONFIRMED · found by U32
- **Where:** `crates/cli/src/main.rs:234` (plus `cli/src/main.rs:235-244`)
- **What:** `read_lr_catalog` copies the catalog and `-wal` (not `-shm`) to `%TEMP%\slcli-lrcat-snapshot.lrcat` and leaves it. Two concurrent runs overwrite each other's snapshot.
- **Scenario:** A catalog of a few GB (estimated) is copied every run, taking seconds on SSD or tens of seconds on HDD (estimated), and stays in %TEMP%. A second run can open a half-copied file.
- **Fix (recommendation):** Use a unique temp name and delete it (with `-wal`/`-shm`) via a drop guard, or open the original read-only with `?mode=ro&immutable=1` when Lightroom is closed.
- **Verifier:** Fixed name, full copy and no cleanup confirmed; catalog size not verified.

**MCP-33 · slcli matches paths without canonicalising, so a relative <dir> matches nothing in the Lightroom catalog** — correctness · CONFIRMED · found by U32
- **Where:** `crates/cli/src/main.rs:431` (plus `cli/src/main.rs:273`, `:370`, `:380`)
- **What:** Shot paths come straight from `WalkDir::new(&args.dir)`, so they are relative when the argument is. `normalize_path` only swaps slashes and lowercases, so it never matches Lightroom's absolute keys. The skip-own-output test `path.starts_with(&out_dir)` fails the same way when `--out` and dir are spelled differently.
- **Scenario:** `slcli sheets . --lr-catalog ...` prints "0 picked, 0 rejected, 0 unflagged, 584 not in catalog". With `--recurse` and an absolute `--out` inside `.`, a re-run scans the previous run's sheets as photos.
- **Fix (recommendation):** Make `args.dir` and `out_dir` absolute up front, and key paths with `pathkey::canon`.
- **Verifier:** No absolutize or canonicalize anywhere on this path; confirmed.

**MCP-34 · slcli panics or wraps on unvalidated numeric options (--per-sheet 0, small --tile)** — correctness · CONFIRMED · found by U32
- **Where:** `crates/cli/src/main.rs:514` (plus `cli/src/main.rs:39-45`, `:763-764`, `:798`, `:803`)
- **What:** `group.chunks(args.per_sheet)` panics on 0. In `render_sheet`, `cx + tile - 190` and `tile - resized.width()` are u32 arithmetic that underflows for small tiles; debug builds (which `docs/slcli.md` points at) panic, release builds wrap.
- **Scenario:** `--per-sheet 0` panics "chunk size must be non-zero". `--tile 150` on a rated frame panics "attempt to subtract with overflow".
- **Fix (recommendation):** Use clap `value_parser` ranges (per_sheet ≥ 1, cols ≥ 1, tile ≥ ~200), or `saturating_sub` plus a minimum tile.
- **Verifier:** No range validation on the fields; underflow arithmetic confirmed.

**MCP-35 · MCP get_crop and the preview path rotate the full 45 MP image before cropping or shrinking** — perf · CONFIRMED · found by P03
- **Where:** `crates/ingest/src/lib.rs:553` (plus `ingest/src/lib.rs:470-481`, `:497-505`, `:440-447`, `app/src-tauri/src/main.rs:504`)
- **What:** `oriented_preview_rgb` rotates the full embedded preview (about 135 MB RGB) for orientation 6/8 before the caller crops a small square or shrinks to 2048 px. `thumbnail_jpeg_from_rgb` already shrinks first.
- **Scenario:** `get_crop` on a portrait CR3 spends an estimated 150-300 ms on the rotate. `preview_rgba8` is not dormant: Develop open calls it, so portrait frames pay the same cost there.
- **Fix (recommendation):** Crop or shrink in stored orientation, then rotate the small result.
- **Verifier:** Rotate-before-crop confirmed; corrected the finding: `preview_rgba8` is live (Develop open), which makes the fix worth more. Timings are estimates.

**MCP-36 · Relay reports 'Storylight is not running' when the outcome is unknown, and its retry can resend a write** — error-handling · CONFIRMED · found by U32
- **Where:** `crates/mcp-proxy/src/main.rs:139` (plus `main.rs:130-132`, `main.rs:239-244`, `main.rs:411-421`)
- **What:** `forward()` treats a read failure after a successful write the same as a write failure: it reconnects and resends. If the reconnect fails, the model is told the app is down and to "try again". The app may already have applied `update_frame`, `create_pile` or `undo`. (MCP-4 is one trigger of this path.)
- **Scenario:** The assistant calls `undo`; JW quits Storylight mid-call after the undo commits. The relay reports "not running… try again"; after restart the model retries and undoes a second step.
- **Fix (recommendation):** Retry only when the write itself failed. After a lost reply, return "the app closed during this call; the change may have been applied, check list_history before retrying", and never resend.
- **Verifier:** Same handling of read and write errors confirmed. Needs the app to exit mid-call.

**MCP-37 · Documented `call <tool> '<json>'` breaks under Windows PowerShell 5.1, which strips the inner double quotes** — ux · CONFIRMED · found by U32
- **Where:** `crates/mcp-proxy/src/main.rs:220` (plus `main.rs:41`, `main.rs:229`, `docs/building-mcp-tools.md:118`, `skills/storylight/SKILL.md:111`)
- **What:** JSON arguments arrive only as one argv string. PowerShell before 7.3 drops embedded double quotes when calling a native exe, and the skill's line would not even parse in PowerShell without `&`. Both docs show only the bash form, and Claude Code here runs PowerShell 5.1 as its primary shell.
- **Scenario:** A session runs the skill's command in PowerShell and gets "arguments are not valid JSON (key must be a string…)" with no hint that quoting is the cause.
- **Fix (recommendation):** Accept arguments on stdin, as `@file.json`, or as key=value pairs; or document the Git Bash form or `--%`; mention quoting in the parse error.
- **Verifier:** Single argv channel and the docs' bash-only form confirmed. Git Bash works.

**MCP-40 · pathkey::parent returns drive-relative 'e:' for a file at a drive root, and MCP joins it into 'e:IMG.CR3'** — correctness · CONFIRMED · found by P-C2
- **Where:** `crates/ingest/src/pathkey.rs:161` (plus `app/src-tauri/src/mcp.rs:170-175`, `mcp.rs:356-359`, `mcp.rs:742`, `mcp.rs:801`)
- **What:** `parent("e:/img.cr3")` returns `"e:"`, though `canon` keeps a bare drive as `"e:/"`. `pile_dir` → `frame_file` then does `Path::new("e:").join(name)` = `e:img.cr3`, which resolves against drive E's per-drive current directory.
- **Scenario:** A drive root registered as a collection, with the app started from `E:\some\dir`: `update_pile` / `check_members` look in `E:\some\dir` and report the frames as "not in this stack".
- **Fix (recommendation):** Make `parent` return `"e:/"` for a bare drive, and test `parent("e:/a.cr3")`.
- **Verifier:** Confirmed by trace; needs a drive-root collection plus a non-root per-drive cwd, so an edge case.

**MCP-42 · Project .mcp.json shadows the app's user-scope registration with a relative relay path that is missing in fresh worktrees** — ux · PLAUSIBLE · found by U34
- **Where:** `.mcp.json:4` (plus `app/src-tauri/src/main.rs:1190-1240`)
- **What:** Setup registers `storylight` at user scope with an absolute relay path. The repo's `.mcp.json` registers the same name at project scope as `target/debug/storylight-mcp.exe`. If Claude Code prefers project scope (as documented), a session opened in a fresh worktree likely uses that worktree's empty `target/`, and its storylight tools fail to start although the app is fine.
- **Scenario:** An agent creates `C:\Users\jw\storylight-wt\foo` per CONTRIBUTING and opens Claude Code there. The relay path does not exist until the cold build finishes, the server likely never starts, and the agent cannot use the MCP tools CONTRIBUTING tells it to use.
- **Fix (recommendation):** Drop `.mcp.json`, or rename its entry (e.g. `storylight-dev`) so it cannot shadow the working one.
- **Verifier:** Both registrations and the empty worktree `target/` confirmed. How Claude Code resolves the relative command and treats unapproved project servers was not verified, so the end-to-end outcome is unconfirmed.

**MCP-43 · Lightroom flag read ignores virtual copies; master and copies overwrite each other in the map** — correctness · PLAUSIBLE · found by U32
- **Where:** `crates/cli/src/main.rs:248` (plus `cli/src/main.rs:265`)
- **What:** The query joins `Adobe_images` to `AgLibraryFile` with no `masterImage` filter and no ORDER BY. If a virtual copy is another `Adobe_images` row sharing the file (as Lightroom's schema suggests), one path gets several rows and `map.insert` keeps whichever SQLite returns last.
- **Scenario:** A master is picked and its B&W virtual copy rejected. If the copy's row comes last, slcli likely counts the file as rejected and drops it from the sheets by default.
- **Fix (recommendation):** Add `WHERE i.masterImage IS NULL`, or aggregate per path with a stated rule in `docs/slcli.md`.
- **Verifier:** Query shape confirmed; the schema assumption was not checked against a real catalog. Affects only slcli's optional Lightroom input.

### NIT

**MCP-44 · list_history shows raw unix seconds although fmt_stamp exists** — ux · CONFIRMED · found by U14
- **Where:** `app/src-tauri/src/mcp.rs:108` (plus `mcp.rs:103`, `mcp.rs:485`)
- **What:** The "when (unix)" column prints `created_at` as raw seconds, while `list_capture_times` uses `fmt_stamp`.
- **Scenario:** Asked "which change did I make at 3pm?", the assistant must convert 1791234567 itself or report it raw.
- **Fix (recommendation):** Print `fmt_stamp(Some(h.created_at as i64))` and relabel the column "when".
- **Verifier:** Header and format confirmed; `fmt_stamp` exists at 485.

**MCP-45 · The app's initialize, ping and notification arms are unreachable in production, and they advertise different capabilities from the relay** — refactor · CONFIRMED · found by U14
- **Where:** `app/src-tauri/src/mcp.rs:1261` (plus `mcp.rs:1539-1540`, `crates/mcp-proxy/src/main.rs:375-395`)
- **What:** The relay answers `initialize` and `ping` itself and drops notifications, so the app's arms never run; the app's `initialize` advertises `{tools:{}}`, the relay `listChanged:true`.
- **Scenario:** A builder edits the app's capabilities and sees no effect.
- **Fix (recommendation):** Delete the arms with a pointer to the relay, or share one capabilities constant.
- **Verifier:** Relay handling and the differing capabilities confirmed.

**MCP-46 · mcp.rs `bus_request` helper blocks for up to 30 s, while the bridge command of the same name never waits** — naming-drift · CONFIRMED · found by U26
- **Where:** `app/src-tauri/src/mcp.rs:145` (plus `app/src-tauri/src/bus_bridge.rs:106`)
- **What:** `bus_bridge::bus_request` queues and returns; `mcp::bus_request` waits on `Bus::call` for up to 30 s. The shared name hides the blocking one.
- **Scenario:** Someone copies the mcp.rs helper into a command path expecting fire-and-forget and blocks a thread, or the window thread, for up to 30 s.
- **Fix (recommendation):** Rename the MCP helper to `bus_call`.
- **Verifier:** Opposite blocking behaviour of the two functions confirmed.

**MCP-47 · render_sheet: dead `last`, header comment says 'time range', and the header counts the page's shots, not the group's** — style · CONFIRMED · found by U32
- **Where:** `crates/cli/src/main.rs:739` (plus `cli/src/main.rs:741-748`, `:523-538`)
- **What:** Only the start time is drawn; `last` is discarded with `let _ = last;`. The header counts the page slice. The `sheets()` loop recomputes `slow` and prints the same group line once per page.
- **Scenario:** Each sheet of a 3-page, 30-shot group says "(12 shots)" while the console prints "30 shots" three times.
- **Fix (recommendation):** Draw the time range and the group total (or "page k/n"), drop the dead binding, and compute the group line once.
- **Verifier:** All three points confirmed.

**MCP-48 · sheet.rs names drifted: 'Contact sheets for a pile', and `undecodable` also covers missing or locked files** — naming-drift · CONFIRMED · found by U19
- **Where:** `crates/library/src/sheet.rs:1` (plus `sheet.rs:37`, `sheet.rs:96-98`, `sheet.rs:153`, `app/src-tauri/src/mcp.rs:756`)
- **What:** `render` now serves arbitrary frame sets and samples, not only piles. `undecodable` collects every thumbnail error, including a missing file, which is then reported as "not decodable" / "can't decode".
- **Scenario:** With the card unplugged, every tile says "can't decode" and the assistant concludes the files are corrupt.
- **Fix (recommendation):** Update the module doc; rename to `unavailable` or carry the reason, and print "missing" vs "can't decode".
- **Verifier:** Missing-file path confirmed; the locked-file part is weaker, since a cached thumbnail of a locked file still renders.

**MCP-49 · Sheet filename label can run under the PICK/REJECT marker** — ux · CONFIRMED · found by U19
- **Where:** `crates/library/src/sheet.rs:175` (plus `sheet.rs:180-186`)
- **What:** The filename is drawn from the tile's left edge with no truncation; the flag word is right-aligned in the same row.
- **Scenario:** At `tile=120` (the MCP minimum), `_T1A9103.CR3` and `REJECT` overlap and neither is readable.
- **Fix (recommendation):** Measure with `text_size` and truncate the filename to leave room for the flag.
- **Verifier:** Confirmed; 18 is the font size, not an offset.

**MCP-50 · sheet::render does not reject tile = 0, and a placeholder tile would then panic** — error-handling · CONFIRMED · found by U19
- **Where:** `crates/library/src/sheet.rs:65` (plus `sheet.rs:137`, `sheet.rs:145`)
- **What:** `render` is pub and checks only for an empty frame list. With `tile = 0`, a placeholder rect panics in imageproc and `tile - img.width()` underflows. The only caller clamps to 120.
- **Scenario:** A future caller (slcli convergence, TODO #66) passes 0 and one undecodable frame crashes the request.
- **Fix (recommendation):** Add `anyhow::ensure!(tile > 0, …)`.
- **Verifier:** imageproc 0.25.1 asserts width > 0; confirmed.

**MCP-51 · Relay and Cargo.toml docs say the relay answers 'exactly two things' itself; it also answers ping and silently drops all notifications** — docs-drift · CONFIRMED · found by U32
- **Where:** `crates/mcp-proxy/src/main.rs:9` (plus `main.rs:374-378`, `main.rs:395`, `main.rs:415-419`, `crates/mcp-proxy/Cargo.toml:9-11`)
- **What:** The docs list only `initialize` and the fallback `tools/list`. The code also answers `ping`, returns a local tool error while the app is down, and drops every notification, including `notifications/cancelled`.
- **Scenario:** A reader checking whether cancellation reaches the app finds no mention that it is dropped.
- **Fix (recommendation):** List all local behaviours in both docs.
- **Verifier:** Confirmed; the drop is mentioned only in an inline comment.

**MCP-52 · dev_ tool descriptions narrate history ('replaced TODO.md', 'what TODO.md used to hold'), and tools.json mixes two formatting styles** — comment-rule · CONFIRMED · found by U32
- **Where:** `crates/mcp-proxy/tools.json:501` (plus `tools.json:517`, `tools.json:160`)
- **What:** Two dev_ descriptions narrate history. `rank_stack`'s description points the model at a repo path an end-user session cannot open. Early entries are pretty-printed; dev_ entries are compact one-liners.
- **Scenario:** Mismatch with the rule that docs describe current behaviour only; this is model-facing text.
- **Fix (recommendation):** Describe the current role, drop the repo path, and reformat the file in one style.
- **Verifier:** All quoted text and the style split confirmed.

### Already tracked, still true

- **MCP-1 · MCP render_frames overwrites any existing file in out_dir, including originals, and same-stem frames overwrite each other** — HIGH (verifier downgraded from CRITICAL) · data-safety · tracked as: partly TODO #55(c) (confirm policy for non-undoable writes, still open) · CONFIRMED · found by X05, U14, S11, X02, X03, X04, S14 (×7). `app/src-tauri/src/mcp.rs:1106-1134` takes any `out_dir`, names outputs `<stem>.jpg` and writes them with `std::fs::write`, with no collection or library-root check, no `create_new` and no stem de-duplication. If the out_dir is a collection folder, a JPEG original or the camera half of a RAW+JPEG pair is replaced by a 2048 px re-encode (case-insensitive on NTFS) with no backup. This contradicts SPEC A-10.5. The output-path danger itself is not tracked anywhere, so it is the first thing to fix in this area. Fix: refuse an out_dir inside any collection or the library root, `create_new` with -2/-3 suffixes, de-duplicate stems, write atomically. The "catalog-read-only" docs-mismatch part of the finding was disputed: the doc comment says "never the catalog", which is accurate.
- **MCP-3 · tools.json descriptions for list_history, update_frame, render_frames, search_by_tag and list_frames describe an older tool surface** — MED · docs-drift · tracked as TODO #180 · CONFIRMED · found by U32, S07, U14, S11, R05, S09, R04 (×7). All five claims hold (`crates/mcp-proxy/tools.json:431, 293, 256, 135, 231`). The finders also reported `create_pile`'s "Claude:" label claim, `current_screen_type`'s "unknown" claim, `list_capture_times`' mtime wording and `rank_stack`'s "near-instant once warm".
- **MCP-5 · render_frames exports the camera preview: ignores Develop edits, can upscale despite 'never upscales', JPEG quality 75** — MED · ux · tracked as TODO #84 (the real export); the naming/doc gap is not tracked · CONFIRMED · found by R01, S11, S14 (×3). `crates/ingest/src/lib.rs:441-449`: `DynamicImage::thumbnail` enlarges small sources (a DNG's ~256 px IFD0 thumbnail goes 8x), and the encoder defaults to quality 75. No Develop settings are read.
- **MCP-7 · Relay assumes the app never pushes unsolicited lines, but mcp.rs and TODO #56 plan app-pushed notifications 'with no relay logic'** — MED · docs-drift · tracked as TODO #56 (the feature); the constraint is recorded at `docs/DECISIONS-TO-REVIEW.md:763-764` (verifier correction) · CONFIRMED · found by U14, U32 (×2). `mcp.rs:12-15` is still misleading; following it would mis-pair every later reply.
- **MCP-8 · MCP get_sheet's default 420 px tile misses the 320 px cache, so every tile decodes a 45 MP preview, one at a time** — MED · perf · tracked as TODO #58 (slow sheets over cold thumbnails); the 420-vs-320 cache-key cause and the wrong `sheet.rs:4-8` doc are not tracked · CONFIRMED · found by P03, U19 (×2). Estimated ~13 s per default 30-tile sheet on CR3.
- **MCP-11 · slcli calls rawler directly with no catch_unwind and no looks_like_raw guard; one corrupt raw aborts the whole run** — MED · error-handling · tracked as CODE-REVIEW-FINDINGS #33 (residue); TODO #101 marked done but slcli not consolidated · CONFIRMED · found by U32, R01 (×2). `crates/cli/src/main.rs:156-160`, `:651`, `:661` unguarded. `crates/ingest/src/lib.rs:335-339` wrongly lists slcli as a guarded caller of `thumbnail_jpeg`.
- **MCP-14 · Long MCP calls cannot be cancelled, serialize everything behind them, and are invisible in the Tasks panel** — MED · perf · tracked as TODO #58 (slow sheets as a task resource) and README "Anything slow returns a task resource" · CONFIRMED · found by S11. Lock-step relay (`crates/mcp-proxy/src/main.rs:122-134`), dropped `notifications/cancelled` (`:376`), one request at a time per connection (`mcp.rs:1609-1634`), HEAVY held for the whole call, and no `tasks::` registration.
