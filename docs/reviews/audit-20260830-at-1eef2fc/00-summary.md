# Storylight codebase audit — main @ 1eef2fc (2026-08-30)

> **A snapshot of `1eef2fc`.** Line numbers in this report refer to that commit, and some items have been fixed since: check the code at current `main` before acting on one.

## How this audit was done

The audit read a frozen snapshot of `main` at `1eef2fc` (2026-08-30), checked out as a separate worktree. 73 first-pass reviewers covered it from five angles:

- 38 file-by-file units, which between them covered every tracked source, config and test file;
- 15 end-to-end slices, such as import, Develop, culling and the flow of messages;
- 8 adversarial hunts;
- 7 performance and sequencing reviews;
- 5 naming and docs-drift reviews.

No coverage follow-ups were needed. A completeness critic then named six classes of problem that no reviewer had owned and ran a targeted probe for each (P-C1 to P-C6: builds sharing one catalog, path forms, the UI/backend wire contract, unsafe and Win32 code, idle footprint, first run and degenerate sizes). After deduplication, every finding went through adversarial verification: two independent verifiers for each HIGH or CRITICAL finding and one for each smaller one. Of 1,396 raw findings, 889 were kept and 8 were refuted (see [99-refuted.md](99-refuted.md)).

**CONFIRMED** means a verifier traced the path in the code. **PLAUSIBLE** means the code matches the claim but the consequence was not traced end to end, so treat it as a hypothesis. No code was built or run. Nothing was measured unless a finding says "measured", and those numbers come from the repo's own records (DECISIONS, code comments, earlier probes). Every other cost is an estimate.

A note on one word: the perf findings use "neighbour-first" to mean "what the user will look at next". `docs/async.md` uses "neighbour" for principle 2, being a good neighbour to other software on the machine. The two meanings are different.

## Counts by area and severity

These counts include cross-reviewer duplicates. Inside an area, the section files fold duplicates together under "Also covers". Across areas, the same defect can appear under more than one id (for example CAT-1 = MSG-1 = SHL-1 = XC-1). So there are fewer distinct defects than 889. The 44 CRITICAL and HIGH ids below collapse to 27 distinct defects.

| Area | CRITICAL | HIGH | MED | LOW | NIT | Total |
|---|---:|---:|---:|---:|---:|---:|
| [Import (IMP)](01-import.md) | 3 | 5 | 14 | 30 | 4 | 56 |
| [Library, collections, piles (LIB)](02-library.md) | 2 | 14 | 53 | 92 | 10 | 171 |
| [Culling, XMP, Lightroom (XMP)](03-culling-xmp.md) | 0 | 2 | 10 | 22 | 1 | 35 |
| [Develop and render path (DEV)](04-develop.md) | 1 | 7 | 38 | 68 | 23 | 137 |
| [Colour and default look (COL)](05-color.md) | 0 | 0 | 9 | 18 | 5 | 32 |
| [Quality, analysis, vision (QLT)](06-quality.md) | 0 | 2 | 14 | 67 | 17 | 100 |
| [Messaging, tasks, undo (MSG)](07-messaging.md) | 0 | 1 | 13 | 36 | 4 | 54 |
| [Catalog, schema, migrations (CAT)](08-catalog.md) | 0 | 2 | 12 | 31 | 7 | 52 |
| [MCP, relay, CLI, export (MCP)](09-mcp-cli.md) | 0 | 2 | 14 | 27 | 10 | 53 |
| [Dev mode, build, tests (DVT)](10-devtools-build.md) | 0 | 0 | 8 | 37 | 10 | 55 |
| [Shell, startup, general UI (SHL)](11-shell-ui.md) | 0 | 2 | 11 | 40 | 10 | 63 |
| [Cross-cutting (XC)](12-cross-cutting.md) | 0 | 1 | 6 | 24 | 8 | 39 |
| [Docs vs code (DOC)](13-docs.md) | 0 | 0 | 15 | 24 | 3 | 42 |
| **Total** | **6** | **38** | **217** | **516** | **112** | **889** |

## Fix first

These are all the CRITICAL and HIGH ids, most important first. When an id duplicates another, it sits directly under the one it duplicates and is marked "same as". All 44 are CONFIRMED. Where a row says "tracked", the tracker covers only part of the finding unless the row says otherwise.

| # | Id | Sev | Verdict | Finding |
|---:|---|---|---|---|
| 1 | IMP-1 | CRITICAL | CONFIRMED | Import silently overwrites a different photo with the same filename and still reports "verified", so Delete from card can destroy the original. |
| 2 | IMP-2 | CRITICAL | CONFIRMED | Same as IMP-1 (overwrite in the destination; found by P-C2). |
| 3 | IMP-3 | CRITICAL | CONFIRMED | Same as IMP-1: two events with the same name and year (default `{yyyy}/{name}`) overwrite each other's files. |
| 4 | LIB-1 | CRITICAL | CONFIRMED | "New collection from N photos" moves the originals but leaves their flags, labels, develop edits and .xmp sidecars behind. |
| 5 | LIB-2 | CRITICAL | CONFIRMED | Same as LIB-1. It adds that the move is not undoable and the menu never says files are moved. |
| 6 | LIB-15 | HIGH | CONFIRMED | Same as LIB-1. It adds that stale `xmp_dirty` rows can later write sidecars next to raws that are gone. |
| 7 | DEV-1 | CRITICAL | CONFIRMED | A Develop gesture made while the next photo is still opening overwrites that photo's whole stored edit, with no undo. |
| 8 | DEV-3 | HIGH | CONFIRMED | Same as DEV-1: sliders stay live during the decode. |
| 9 | IMP-5 | HIGH | CONFIRMED | The Delete-from-card guard checks only that the import folder exists, not that the copies are still in it. |
| 10 | IMP-4 | HIGH | CONFIRMED | "Verified" does not check the disk: the fsync error is discarded and the read-back comes from the OS cache. |
| 11 | MCP-1 | HIGH | CONFIRMED | MCP `render_frames` overwrites any file in `out_dir`, including originals, and same-stem frames overwrite each other (partly TODO #55(c)). |
| 12 | QLT-2 | HIGH | CONFIRMED | A per-frame Claim blocks inside rayon workers whose CR3 JPEG decode work-steals other `measure()` jobs, which can deadlock the chore pool on a cold collection. |
| 13 | DEV-8 | HIGH | CONFIRMED | Switching Develop tabs redraws every slider at its default, so the next nudge saves about 0 over the real value. |
| 14 | XMP-1 | HIGH | CONFIRMED | Storylight re-imports its own sidecars on the next folder open, which breaks and deletes flag undo entries. |
| 15 | LIB-4 | HIGH | CONFIRMED | A full re-scan (`library_scan` / `scan_now`) with existing piles turns every draft pile into loose singletons, permanently. |
| 16 | LIB-12 | HIGH | CONFIRMED | The drawer's key handler stays live in Develop and Analysis, so P/X/U flag the hidden drawer's frame, not the photo on screen. |
| 17 | XMP-2 | HIGH | CONFIRMED | Same as LIB-12, and it adds that C sets the cover and Enter/arrows act on the hidden drawer. |
| 18 | LIB-13 | HIGH | CONFIRMED | Opening a Welcome filler photo keeps an earlier pile's `developContext`: the title, Info, Analysis, arrows and decode-ahead all target the wrong photos. |
| 19 | LIB-16 | HIGH | CONFIRMED | Same as LIB-13 (P-C6). |
| 20 | DEV-5 | HIGH | CONFIRMED | Same as LIB-13, seen from Develop. |
| 21 | DEV-7 | HIGH | CONFIRMED | Same as LIB-13, seen from Analysis; the Develop tab then replaces the user's photo. |
| 22 | SHL-2 | HIGH | CONFIRMED | Same as LIB-13, seen from the shell. |
| 23 | LIB-3 | HIGH | CONFIRMED | `images_of` matches every subfolder, so a parent collection shows its child collections' photos as tiles with wrong paths. |
| 24 | CAT-2 | HIGH | CONFIRMED | Same as LIB-3, from the catalog side. It adds that the query is a full-table scan. |
| 25 | CAT-1 | HIGH | CONFIRMED | Window-thread catalog writes wait on the writer mutex, which the sidecar seed holds while it reads and parses every .xmp (TODO #166(d) covers the ordering only). |
| 26 | MSG-1 | HIGH | CONFIRMED | Same as CAT-1. |
| 27 | SHL-1 | HIGH | CONFIRMED | Same as CAT-1. It adds that the seed holds the writer on every open, not just the first. |
| 28 | XC-1 | HIGH | CONFIRMED | Same as CAT-1. It adds that the seed runs twice per open (`library_open` and `scan_now`). |
| 29 | DEV-4 | HIGH | CONFIRMED | Masked sensor border is rendered: rawler's `crop_area` is never applied, and the bias carries into the Lightroom-calibrated BASE_TONE. |
| 30 | MCP-2 | HIGH | CONFIRMED | MCP flag lookups use `to_ascii_lowercase` on backslash-joined paths, so `list_frames`, `get_frame_metrics` and sampled sheets never see flags. |
| 31 | LIB-11 | HIGH | CONFIRMED | Every sharpness-pass completion wipes the pick/reject badges off all grid cards (display only). |
| 32 | LIB-14 | HIGH | CONFIRMED | One collection opened by different path spellings misses its in-flight scan and starts a second one (a likely cause of TODO #186's "Grouping 0 of N"). |
| 33 | LIB-7 | HIGH | CONFIRMED | A Home pile tile opens the pile's drawer and then closes it again (`focusFrame` is applied twice). |
| 34 | IMP-6 | HIGH | CONFIRMED | Each cold thumbnail decodes the full 45 MP embedded JPEG (443 ms measured) to make a 320 px tile. |
| 35 | LIB-9 | HIGH | CONFIRMED | Same as IMP-6, across the grouping scan, thumb:// and sheets. |
| 36 | IMP-8 | HIGH | CONFIRMED | The "metadata-only" EXIF pass reads the whole raw payload of every CR3/CR2 and sits ahead of the grouping scan on the shared index pool. |
| 37 | LIB-8 | HIGH | CONFIRMED | Same as IMP-8 (the full read only). The old TODO #186 entry is archived, so this needs re-tracking. |
| 38 | DEV-6 | HIGH | CONFIRMED | Same as IMP-8, from the Develop Technical card (TODO #186, listed there as unconfirmed). |
| 39 | LIB-6 | HIGH | CONFIRMED | The EXIF pass starts first on every collection open and shares the index pool, so a first visit's grouping scan queues behind it (fix direction in TODO #186). |
| 40 | LIB-5 | HIGH | CONFIRMED | A departed collection's grouping scan holds the shared index pool, so the visible collection's scan waits until the first one nearly finishes. |
| 41 | LIB-10 | HIGH | CONFIRMED | The grouping scan fingerprints in rayon range order, so the first screen of piles fills last and arrives out of time order. |
| 42 | QLT-1 | HIGH | CONFIRMED | Ranks and trophies arrive only when the whole quality pass ends, in directory order, with no progress shown. |
| 43 | IMP-7 | HIGH | CONFIRMED | Post-import analysis starts only after the whole import, so the first open cold-decodes for grouping (TODO #186). |
| 44 | DEV-2 | HIGH | CONFIRMED | Holding an arrow key in Develop starts a full raw decode per key repeat that is never cancelled (TODO #166(a), still open). |

### Suggested order of work

1. **Stop data loss** (do this before anything else):
   - IMP-1/2/3: never rename over a differing file, and catch duplicate filenames before the copy.
   - IMP-5: stat and size-check each copy before Delete from card, and build the list server-side.
   - IMP-4: propagate the `sync_all` error and verify against the media.
   - LIB-1/2/15: re-key every path-keyed row and copy the sidecar on a move, or refuse the move until that exists.
   - DEV-1/3: disable edit controls until the open's stored edit has loaded.
   - DEV-8: build the panel from `developState`.
   - MCP-1: refuse an existing file and de-duplicate stems in `render_frames`.
2. **Undo integrity and hangs:**
   - XMP-1: make the seed recognise Storylight's own sidecars (compare against the drain's stamp, not `edited_at`).
   - QLT-2: take no blocking Claim inside a rayon worker; use try-claim and skip, or claim outside the pool.
   - LIB-4: do not re-mark draft piles as kept in `apply_stored`.
3. **Right photo, right target:**
   - LIB-12/XMP-2: scope the drawer's key handler to the Library view.
   - LIB-13 group: reset or replace `developContext` on every open (`openFrameInPile` / `openSinglePhoto`).
   - LIB-3/CAT-2: restrict `images_of` to direct children.
   - LIB-14: use one canonical key for every collection map.
   - LIB-7, LIB-11, MCP-2: these are small UI and MCP fixes.
4. **Window thread:** CAT-1/MSG-1/SHL-1/XC-1. Parse sidecars with no lock held, then take the writer for one short transaction. This is the cheap fix, and it is not in TODO #166(d). Then continue #166(d)'s move of the sync writes to an ordered receiver.
5. **First-open speed:** in this order:
   - IMP-8/LIB-8/DEV-6 + LIB-6: take dimensions from the header, and move the EXIF pass to `chore_pool` after the scan.
   - IMP-6/LIB-9: a small-preview thumbnail path.
   - LIB-5 + LIB-10: scan priority and in-order fingerprinting.
   - QLT-1: per-pile, open-pile-first ranking.
   - IMP-7: per-file hand-off to analysis during import.
   - DEV-2: a newest-wins decode worker.
6. **Render correctness:** DEV-4. Apply `crop_area`, then re-run `lr_calibrate`, because the current BASE_TONE fit was made on the uncropped render.

## Performance and sequencing

These are ranked by the expected user-visible gain on JW's main workload: R5 CR3 shoots of 1,000-2,000 frames, mostly first opens and culling. All gains are estimates unless marked measured. "Tracked" means an existing TODO, DECISIONS or REVIEWS-WANTED entry already points at the item.

| Rank | Ids | Change | Estimated gain |
|---:|---|---|---|
| 1 | IMP-8, LIB-8, DEV-6, LIB-6, LIB-39, QLT-30 | Get CR3 dimensions from the CMP1/IFD0 header, never from `raw_image(dummy)`. Move `read_exif_under` to `chore_pool` behind `wait_for_scans`, or start it after grouping. | First open of 1,300-1,800 frames: about 49-80 GB of reads avoided (about 20 s on NVMe, minutes on HDD/USB), and "Grouping 0/N" no longer waits behind it. |
| 2 | IMP-6, LIB-9, IMP-18 | Small-preview path for thumbnails up to about 1024 px: a DCT-scaled JPEG decode or the CR3 PRVW box. Use `into_rgb8` now. | Cold grouping of 1,300 frames from about 115 s to about 15-25 s; the 443 ms per tile is measured. Peak memory about 2.4 GB to 1.2 GB. Check tone values first, since tone is measured from this thumbnail. |
| 3 | QLT-1 | Measure the open pile, then visible stacks, then the rest. Publish `quality/ranked` per pile, and wire the existing progress counter. | Open pile's winner in about 3-4 s instead of about 7.5 min for an unmeasured 1,300-frame folder (scaled from the measured 617 s / 1,797 frames). |
| 4 | LIB-5, LIB-14 | Demote or pause a departed collection's scan while the visible one scans. Use one canonical key so re-opening a collection re-adopts its own scan. | The second collection's first partial in about 0.5-1 s instead of 30-130 s. |
| 5 | LIB-10 | Use an in-order shared cursor instead of `par_iter` ranges in the grouping scan. | First screen of piles in about 3.5 s instead of about 18 s, filled in time order. |
| 6 | CAT-1, MSG-1, SHL-1, XC-1, XMP-6, IMP-26, CAT-17 | Read and parse sidecars before taking the writer, then apply them in one short transaction. `meta_get` should read through `reader()`. | Window-thread freezes of hundreds of ms to seconds on open drop to a hold under 50 ms. |
| 7 | LIB-23, LIB-21, LIB-40, LIB-46 | `library_open` returns `read_piles` at once and runs the seed as a chore that publishes `flag/changed`. Reload after a pile undo with a read-only `read_piles`. Read piles once and render once. | Grid shows 0.2-0.6 s earlier warm (seconds cold) on every visit, and the same on every pile Ctrl+Z. About 190 ms to 25 ms of catalog reads per open (synthetic measurement of parts). |
| 8 | DEV-2, DEV-16, DEV-104 | One newest-wins decode worker (or 1-2 permits), a held-key throttle, and decode-ahead on a pool that really runs at lowered priority. | Holding an arrow no longer starts about 15-30 decodes per second (1.5-3 GB). The frame you land on appears at decode speed instead of seconds late. |
| 9 | QLT-4, QLT-65, QLT-46, QLT-21 | One shared downscale (box-down to about 1,600-2,000 px) in `measure` for stats, subjects and the thumbnail. Pass orientation in instead of re-parsing. | About 300-400 ms of CPU per frame, roughly 1.5 min of wall time per 1,300-frame pass on 5 chore threads. |
| 10 | IMP-7, QLT-75 | Hand each file to analysis right after `commit_temp`, and have `analyse_folder` write the `.sig`. Stop the stats and quality passes from racing over the same frames. | The first open of a fresh import is mostly cache hits instead of cold decodes; the three passes over the same raws (TODO #186) become one. |
| 11 | DEV-41, DEV-18, DEV-56 | Debounced single-frame prefetch of the drawer's focused frame. Send Blank only on a decode-ahead miss. Keep the decode cache when going to Analysis. | Develop open from the Library in about 100 ms instead of 0.9-1.0 s; no 60-110 ms black flash per step; no 800 ms re-decode coming back from Analysis. |
| 12 | QLT-71, QLT-72, DEV-42 | `#[serde(flatten)]` for unknown fields in stored records, and a generator version or per-worktree directory for dev-build caches. | Alternating exes no longer re-decodes and re-detects every frame: about 15-30 min of chore CPU per 2,000-frame switch, live today. |
| 13 | CAT-9, CAT-6, CAT-27, CAT-30, CAT-31 | Chunk bulk writers (about 200 rows per transaction). Skip unchanged rows in the UPSERT. Resolve the collection once per batch. Make the capture-time repair a one-shot migration. Add partial indexes. | Writer hold per background commit about 300-780 ms down to 15-40 ms (synthetic, measured by the finder), so P/X stops waiting behind it. |
| 14 | SHL-3 | Open the catalog on a worker behind a ready cell, and set the window background to the splash colour. | 113-135 ms off every launch (synthetic, measured); no "Not Responding" on a migration launch. |
| 15 | LIB-17, LIB-67, XC-5, LIB-159, LIB-75 | Make one `DirEntry` pass per folder, or take counts from `photos`. Cache counts. Paint cached lists first. Render Home once. | About 0.5-2 s of I/O per Home visit with 10 large recents, more on HDD; no 20 s stall from an offline NAS recent. |
| 16 | QLT-3, QLT-8, QLT-50 | Give user actions their own detector lane, or have the presenter read stored detections. Store the 1,024 px image in `measure`. | Analysis on an unmeasured frame: removes a 0.2-1.4 s wait behind chores and about 300-450 ms per step. |
| 17 | DEV-29, DEV-57 | Resolve a named DCP by its conventional path first, and key decode-ahead by (path, profile). | About 800 ms per step for photos with a picked profile; no 20 s cold index wait. |
| 18 | IMP-9 | Pipelined copy: a reader thread feeding a writer/hasher, keeping per-file fsync, verify and rename order. | 1,300 CR3s card to HDD: up to about 620 s down to 390 s (an upper bound). |
| 19 | DEV-28, MCP-35, DEV-52, MCP-8, MCP-26 | Shrink or crop before rotating. Use the cached 320 px size in Develop and for the sheet default. Clamp sheet size. | 100-250 ms per portrait open; 0.45 s per cropped frame; a default 30-tile CR3 sheet about 13 s down to cache speed. |
| 20 | DEV-9, DEV-15 | Decode non-raw files on the blocking pool with a u8-to-f16 LUT, and allow prefetch for them. | 0.4-3 s per JPEG/TIFF step off the render thread (matters less for a raw shooter). |
| 21 | XMP-33, LIB-110, LIB-109, LIB-152, LIB-112, QLT-83, QLT-49 | Incremental grid repaints (touched paths only, one per rAF), a key-to-element map, and memoised ranking per folder. | P/X at key repeat from 5-15 ms down to under 1 ms; tens to hundreds of ms per ranking or drawer close. |
| 22 | QLT-15, MCP-6 | Filter on camera and develop tags first; read analysis records only for people tags or for rows shown. | `search_by_tag` over 50k frames: 5-12 s warm down to about catalog speed; `list_frames` on a parent no longer touches 20k files. |
| 23 | DEV-47, SHL-16, SHL-53, MSG-4, QLT-74, LIB-143, SHL-46, DEV-114 | Free the decode cache off the window thread. Snapshot processes in-process. Pause tickers and slideshows when minimised. Trim the message log. Sample disk free space every 30-60 s. Release the dGPU when outside Develop. | Small per event (5-30 ms, 100-300 ms of CPU per Alt-Tab), but continuous: idle wakeups, up to about 200 MB of unread strings, and the dGPU held awake on battery. |
| 24 | MSG-3, MSG-13, MSG-48 | Re-check the health gate between frames, and use background I/O priority for chores. | A pass admitted at green no longer runs minutes at red. Hypothesis: 300-600 ms off a Develop open on a USB HDD while a chore reads. |
| 25 | DEV-11, DEV-19 (tracked TODO #166(c)) | Use workgroup-local histogram buckets and asynchronous readback. | About 96 ms (96-220 ms measured) of render-thread blocking per histogram refresh. |
| 26 | DVT-8 | `opt-level = 3` for library, pipeline, vision and ingest in the dev profile, or measure the gap once. | Hypothesis: in-house pixel loops 1.5-4x faster in JW's daily exe. |

## Rename and refactor

| Old name / location | Proposed | Why (ids) |
|---|---|---|
| "sharpness" pass: task kind, label, log, perf budget, "Check sharpness" button, `qualityScores`, `ensureQuality` | "quality" / "ranking" pass (for example "Rank photos") | It measures blown area, tone and people too (QLT-17, QLT-52, QLT-53) |
| `loupe` in `ui/library.js` (`openLoupeG`, `.stack-loupe`, `refreshLoupeAfterMove`) | `drawer` | "Loupe" is also the MCP 100% crop tool; the drawer has three names (LIB-79, SHL-31) |
| "stack" in MCP parameters, screen names and UI strings; `list_catalog_sheets` | "pile"; `list_piles` (or a name that matches what it lists) | README says the code calls it a pile (XC-9, MCP-25) |
| Welcome (tab) vs home (code, docs) vs "welcome" (MCP) | One name everywhere | SHL-15 |
| `Grouping.is_pile` | `kept` | It now means "not a draft" (LIB-73) |
| In-memory "grouping" types and helpers | "pile"; keep "grouping" only in catalog scope strings | LIB-98, LIB-87 |
| `sync_commands.rs` | `window_thread_commands.rs` | It is the window-thread allow-list, not sidecar sync (SHL-55) |
| `renderDevelopNav` | `renderDevelopInfo` | It renders no nav (DEV-53) |
| `flushDevelopSave` | Split into save-flush and render-flush | It also drops queued renders and swallows errors (DEV-50) |
| `OpenResult.decode_ms`, UI "Decode: N ms" | `open_ms`, "Open: N ms" | It carries the whole open time (DEV-58, DEV-94) |
| `upload_ms`; Params latency shown as "core render" | Rename to what they time | DEV-126, DEV-122 |
| `dehaze_adaptive` (PipelineParams, shaders); `temp` vs Temperature | `encrisp`; one key per slider | DEV-117 |
| `phash` | `dhash` | It holds a dHash (XC-33, LIB-104) |
| `Health::gate_min` | A name that is not "gate" (for example `worst_signal`) | It is documented as explicitly not the gate (MSG-18) |
| `last_change.path` | `key` | It holds `pile:`, `cover:` and `order:` keys (MSG-29) |
| `collection/cover`, `develop/saved` facts | `<family>/changed` | One topic pattern (MSG-19) |
| Resource and task names in `tasks.rs` | Names that match the work | MSG-39 |
| `actor_of` / `actor_name` in `mutations/flag.rs` | `mutations/mod.rs` | Every mutation imports flag for them (MSG-20) |
| "Restore last_change" match copied six times | One helper in history.rs | MSG-25 |
| mcp.rs `bus_request` | `bus_request_blocking` | It blocks up to 30 s; the bridge command of the same name never waits (MCP-46) |
| MCP `update_frame.sequence_id` | Remove, or implement chaining | Nothing reads it (MCP-10) |
| Ingest `Group` | `Event` | It sits next to the library's `Grouping` (IMP-36) |
| `ingest_reveal` | `library_reveal`, using `pathkey::display`, and accepting only folders | It serves the Library under the `ingest_` namespace and launches any path (IMP-24 note, IMP-33) |
| "Load pass", `LoadedImage`, `load_images` | Name it the scan's mtime fallback | The Load pass no longer exists (LIB-88, CAT-28) |
| `Row.grade` (Analysis) | `score` | The README glossary says the number is the score and the letter is the grade (QLT-31) |
| `acr3_curve` module | A tone-helper module name; keep the ACR3 curve as comparison-only | COL-17 |
| "Camera neutral" (Storylight's profile) | A name no DCP uses, with the old string kept as an alias | It collides with Adobe's "Camera Neutral" (COL-12) |
| `is_media` vs `is_media_path` | Names that say which one includes video | Opposite video semantics (XC-21) |
| `hhmm()`; `dev-` ids meaning both Develop and Developer mode; `DevSettings.repo` doc | `stamp()`; `develop-` vs `devmode-`; fix the doc | DVT-47, XC-25, DVT-48 |
| Settings cog title "Import settings" | "Settings" | The dialog holds much more now (SHL-22) |
| "Dissolve" wording | Say the frames become loose | They are never re-grouped (LIB-115) |
| photo / image / frame / shot | One documented glossary | README's rule matches neither the code nor its glossary (XC-24) |
| `app/src-tauri/src/main.rs` (six jobs, "Phase 0 shell") | `develop_cmds.rs`, `viewport.rs`, `claude_setup.rs`, `thumbs.rs`, `sidecars.rs`; `AppState` to `RenderState` | SHL-25, XC-19 (partly CRF #35/#36) |
| `crates/library/src/lib.rs` (1,500 lines) | `grouping.rs`, `quality.rs`, `pools.rs` | LIB-94 |
| `library_cmds.rs` as home of shared pile logic | A `piles` module that mutations and MCP import | LIB-153 |
| `storylight-ingest` as the de facto core crate | Move paths, atomic writes, media predicates and the panic guard to a core crate | XC-13 |
| `render.rs` reading main.rs globals | Own its supersede state and the edit-to-params mapping | DEV-62 |
| `Catalog` vs `CatalogTx` duplicate writes | One implementation | `develop_write` already lost the corrupt-row backup (CAT-11, DEV-17) |
| Pile names in two stores, `pile/name` addressed by anchor key | One store, addressed by uuid | A stale name follows the anchor file (LIB-32) |
| `ui/library.js` (Welcome + half of Develop), `ui/main.js` (shell + Import + Settings) | `home.js`, `develop` split, `import.js`, `settings.js` | XC-27, SHL-39 |
| Dead registered commands: `library_new_pile`, `library_dissolve_pile`, `ingest_unmerge`, `open_preview`, `bus_publish` | Remove, or mark dormant in docs | LIB-70, LIB-141, IMP-24, DEV-102, MSG-23 |
| KEYMAP `next`/`prev` (rebindable but never read) | Wire them or remove them from Settings | LIB-36, SHL-8 |
| `lower_current_thread_priority` in library and pipeline; three raw-header guards; five cache-dir helpers; hand-rolled path normalisers | One shared helper each | XC-11, XC-16, XC-15, XC-18, XC-26 |
| Duplicated UI helpers (rename-in-place x3, slider set x6, crumbs x4) | One helper each | LIB-118, DEV-51, LIB-132 |
| `devtools.rs` (1,852 lines, own SQLite) and vision trial modules in app crates | A dev-only crate or feature | DVT-15 |

## Systemic themes

These are recommendations; JW decides on any rule change.

1. **A path has many spellings, and path-keyed data is not moved with the file.** Paths are compared by their raw strings, mixed with ASCII lowercase in Rust and Unicode `toLowerCase` in JS. Rows, caches and sidecars keyed by path are left behind when files move or folders are relinked. Examples: LIB-14, XC-6, XMP-10, MCP-2, LIB-1, LIB-48, CAT-4, CAT-5, XMP-15, LIB-3/CAT-2, LIB-101/CAT-29, CAT-19, LIB-161, CAT-39. *Rule:*
   - Make a canonical key newtype the only type that crosses a boundary.
   - The UI uses only keys handed to it by the backend.
   - Every move or relink goes through one `relocate(from, to)` that re-keys every path-keyed table and cache and moves the sidecar.
   - Add tests with backslash, non-ASCII-capital and nested-folder paths.
2. **The single catalog writer is held across file I/O and whole-collection batches, and the window thread waits on it.** Examples: CAT-1/MSG-1/SHL-1/XC-1, XMP-6, CAT-9, CAT-6, CAT-17, IMP-26, LIB-21, DEV-13, SHL-3, XC-2. *Rule:*
   - No file I/O while the writer is held.
   - Bound every transaction (by row count or time).
   - Reads go through the reader pool.
   - No command on the window-thread allow-list may touch the catalog.
   - Fix CONTRIBUTING's statement that `#[tauri::command(async)]` equals the blocking pool.
3. **Async replies and handlers act on whatever is on screen when they arrive.** Examples: LIB-26, LIB-38, LIB-29, LIB-13 group, LIB-12/XMP-2, DEV-1/3, DEV-8, DEV-24, DEV-26, MSG-11, LIB-20, LIB-45, LIB-49, LIB-129. *Rule:*
   - Every UI `await` checks a navigation/generation token before it paints or writes.
   - Edit controls stay disabled until the open's stored edit has loaded.
   - Key handlers are scoped to the active view.
   - A pause is a lease that expires unless renewed.
4. **Background work is scheduled per collection, not per item.** Pools are shared with no priority, results are published at the end, the health gate is checked once, and work blocks inside rayon. Examples: LIB-5, LIB-6, LIB-10, QLT-1, QLT-2, QLT-3, QLT-8, MSG-3, IMP-7, DEV-2, DEV-16, MSG-48, IMP-8. *Rule:*
   - Schedule per item, with a priority order: open pile, then visible, then the rest.
   - Check the gate per item.
   - Publish partial results.
   - Never take a blocking lock inside a rayon worker.
   - Keep one table in `docs/async.md` that names each pass's pool and priority, and review changes against it.
5. **Transient failures are recorded as permanent, and parse failures silently become defaults.** Examples: SHL-5/SHL-10, LIB-25/LIB-47, QLT-5, QLT-24/QLT-73, COL-22, CAT-13, CAT-41, IMP-35, DVT-18, DEV-43, DEV-103, MSG-41, LIB-18/LIB-64 (a "recycle" that permanently deletes). *Rule:*
   - Separate "cannot decode" from "could not read".
   - Store the reason and the decoder version, and retry after an upgrade.
   - A failed parse of stored state is backed up and surfaced, never replaced with defaults.
   - Any delete that can bypass the Recycle Bin warns first.
6. **Several builds share one catalog and one set of caches, and nothing records which build wrote what.** Examples: DEV-42, QLT-71, QLT-72, MSG-40, XC-28, IMP-52 (and the critic's probe P-C1). *Rule:*
   - Put `#[serde(flatten)] extra` on every stored struct.
   - Add a writer or generator version to records and caches.
   - Give dev builds per-worktree cache directories.
   - Test that an old exe saving a new record keeps the unknown fields.
7. **Checks that cannot fail, and tests that skip silently.** Examples: IMP-4 ("verified" from cache), DVT-6 (render_smoke prints OK on a shader error), DEV-32, DEV-33 (GPU tests report "ok" without running), COL-4 (an assert that cannot fail), XC-17 (tests drive hand-written copies of production code), MSG-27, DVT-36/37/39 (ui-smoke checks names only), CAT-34. *Rule:*
   - A skipped GPU or real-raw test reports as skipped, not passed.
   - Tests call the production function.
   - Verification compares against the destination, not a cached copy.
   - ui-smoke checks argument and reply field names against the Rust structs.
8. **Docs and comments drift, comments narrate history, and copied helpers diverge.** Examples: DOC-1, DOC-2, DOC-4, DOC-7, MSG-10, MSG-14, DEV-36, MCP-3, MCP-12, DOC-14, DOC-15, XC-8, DOC-20, CAT-3. Duplication: LIB-118, DEV-51, CAT-11, MSG-25, QLT-29, MCP-23. *Rule:*
   - Update docs in the same commit as the behaviour change, and have the reviewer check it.
   - Add a grep check that flags "used to", "no longer", "was" and finding numbers in comments.
   - Design docs carry a status line that is checked at review.
   - A second copy of a helper needs a stated reason.

## What this audit did not cover or could not establish

**Nothing was run or measured.** No cargo build, test or app launch was allowed, and the app log in `%APPDATA%` was not read. Every cost is an estimate unless a finding quotes a number the repo already measured. Catalog costs are given at 40k photo rows, because JW's real row count is not recorded anywhere and the costs scale linearly with it. The "catalog open" perf line in the app log is the place to measure the startup cost.

**Behaviour that was reasoned, not observed:**
- Lightroom's side of the round trip: whether it keeps foreign XMP namespaces, how it renders after a ProcessVersion change, and crop on rotated frames (XMP-4, XMP-8, XMP-12; TODO #92).
- Whether WebView2/Tauri delivers invokes in send order (MSG-43).
- Whether WebView2 cancels thumb:// requests for removed images.
- Whether SHFileOperationW accepts forward-slash or long paths (LIB-69, SHL-13).
- Named-pipe squatting by a second account (MCP-15/16).
- explorer.exe comma parsing for `ingest_reveal`.
- SQLite expression collation and FK-versus-trigger ordering.
- The DirectML import and ORT arena sizes.
- Condvar wake order.
- Real wgpu device-lost and error callbacks.
- DPI and text-scale behaviour.
- rayon `find_work` order (verified for LIB-6 against rayon-core 1.13; P06 did not check the locked version).

**Coverage:** every one of the 38 file-by-file reviewers reported reading every line of its range (checked in the workflow journal). That includes all of `ui/library.js` (three units), `ui/develop.js`, `ui/index.html`, `ui/main.js`, `crates/pipeline/src/lib.rs` (three units), all six shaders, `color.rs`, `dcp.rs`, `acr3_curve.rs`, `base_tone.rs`, the vision crate, the catalog, and every test and example. An earlier draft of this paragraph listed those as "not read". That list was the slice, hunt and perf reviewers saying which files *outside their own assignment* they had not traced, so it was wrong as a statement about the audit. What is true:
- Each line had one dedicated reader, plus whichever slices and hunts passed through it. Several serious findings were found by only one reviewer (QLT-2, for example), so a second independent pass over the riskiest files would likely find more.
- Four reviewers hit the 25-finding cap (U07, R01, R02, R05). Each dropped only minor items, and those are listed under "Leads seen but not filed".
- Comments that narrate history (against the project's comment rule) were seen at many sites but left out by reviewers whose lens was something else (X08: about 30 sites in tests; R02, R05: UI and sidecar code). No one swept for them.
- *Docs:* the code audit checked only the docs' concrete claims. The separate docs audit (19-docs-summary.md) covers the rest.

**Lens gaps the critic raised, all probed (P-C1 to P-C6):** builds sharing one catalog (no writer version anywhere); `\\?\`, UNC, MAX_PATH and cloud-placeholder paths (about 96 `to_string_lossy` sites); a full field-level UI/backend contract check (ui-smoke checks names only); the unsafe surface as a whole (about 23 shipping sites); idle footprint; first run and degenerate sizes. The critic checked and dropped licence compliance and thumb-URL encoding, and found that every emitted Tauri event has a listener. The probes give each class a first pass, not a full sweep.

**Leads seen but not filed as findings** (small, or outside the reviewer's range; worth a look):
- `ingest_split` / `ingest_forget_edits` save in two transactions (U10).
- `ingest_delete_from_card` reuses the IMPORTING key, so a "Make another copy" started during a delete leaves the UI waiting forever (U21).
- A dropped `notifications/cancelled` keeps the HEAVY lock for a cancelled `rank_stack` (U32).
- The relay exits for good on one invalid-UTF-8 stdin line (X03).
- `subjects::detectors()` caches a failed open for the life of the process (X07).
- `clear_decode_cache` does not cancel in-flight prefetches (X07).
- The decode-ahead Inflight guard clears its mark while a second decode is still running (X07).
- `pileRequestsInFlight` is one shared counter that hides Claude's pile facts (S08).
- `health::latest()` has no staleness check (S08).
- The exit-time `VACUUM INTO` runs under the writer on the event-loop thread (S10).
- `update_pile`'s read-then-request can drop a concurrent drag (S11).
- A failed merge-drag is only logged (U06).
- Ctrl-click in the drawer leaves the focus cursor on an unselected frame (U07).
- The similarity slider is ignored during a running scan (P02).
- `git` calls in dev tools have no timeout (U15).
- A JPEG misnamed `.CR3` fails because the format is picked by extension (X03).

## Sections

- [01 Import (IMP)](01-import.md)
- [02 Library, collections and piles (LIB)](02-library.md)
- [03 Culling, XMP sidecars and Lightroom interop (XMP)](03-culling-xmp.md)
- [04 Develop and the render path (DEV)](04-develop.md)
- [05 Colour science and the default look (COL)](05-color.md)
- [06 Quality, analysis, ranking and vision (QLT)](06-quality.md)
- [07 Messaging, tasks, mutations and undo (MSG)](07-messaging.md)
- [08 Catalog, schema and migrations (CAT)](08-catalog.md)
- [09 MCP, relay, CLI and export (MCP)](09-mcp-cli.md)
- [10 Dev mode, build tooling and tests (DVT)](10-devtools-build.md)
- [11 Shell, window, startup and general UI (SHL)](11-shell-ui.md)
- [12 Cross-cutting: naming, duplication, architecture (XC)](12-cross-cutting.md)
- [13 Documentation vs code (DOC)](13-docs.md)
- [99 Refuted findings](99-refuted.md)

## Documentation audit

A separate audit of every markdown doc (PRC, DEC, TRK, ARC, DSN, DXC ids) is in [19-docs-summary.md](19-docs-summary.md) and sections 20-25.
