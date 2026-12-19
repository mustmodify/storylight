## Import (IMP)

Import covers finding cards (`list_devices`, `cmd /C vol`), scanning DCIM into events (`scan`, keys, splits/merges/names), copying with verify (`import_group`, `copy_to_temp`, `commit_temp`), the import record and collection rows (`ingest_cmds.rs`), Delete from card, and the Import screen in `ui/main.js`. The copy itself is careful about temps and resumes, but "verified" promises more than it checks. Import flattens files into one folder by filename and renames over whatever is already there, so a different photo with the same name is silently replaced and the import still reports verified. That unlocks Delete from card, and the delete guard checks neither the bytes nor whether the files are still in the folder. Fix first: **IMP-1** (never overwrite a differing file; catch duplicate names), **IMP-5** (per-file check before Delete from card), **IMP-4** (propagate the fsync error; verify against the media, not the cache). On performance, **IMP-6** (full 45 MP decode per thumbnail) and **IMP-8** (the "metadata-only" EXIF pass reads every raw payload and blocks grouping) are the biggest first-open costs.

### CRITICAL

**IMP-1 · Import silently overwrites a different photo that has the same filename, then still reports the import as verified, so Delete from card can destroy the original** — data-safety · CONFIRMED · found by U21, U20, S01, X02, X03, X08, P-C2, P-C6 (×8)
- **Where:** `crates/ingest/src/lib.rs:783` (also `lib.rs:784-785` size-only "already" check, `lib.rs:806` "differs — fall through and re-copy", `lib.rs:986-991` commit_temp renames over dest, `lib.rs:881` verified flag, `lib.rs:237-260` scan walks all of DCIM, `lib.rs:291-294` filename-only content hash, `lib.rs:1149`/`1163-1187` default template `{yyyy}/{name}`, `app/src-tauri/src/ingest_cmds.rs:252-255`, `ingest_cmds.rs:319-323`, `ingest_cmds.rs:384-411` delete guard, `lib.rs:1035-1043` delete_from_card; contrast `app/src-tauri/src/library_cmds.rs:1494-1510`, which refuses this same clobber)
- **What:** `import_group` writes every shot to `dest_dir.join(shot.filename)` with no collision check. An existing file of a different size (or, with verify on, a different hash) is treated as a bad earlier copy and renamed over. Only verified temps are ever published at a real name, so a differing file there is a different photo, not a bad copy. The outcome still counts the frame as copied and sets `verified=true`, the flag that gates Delete from card.
- **Scenario:** (1) Same event name in the same year: "Soccer" in February and again in November after the R5 counter wraps; both resolve to `2026/Soccer`, and November's `IMG_0412.CR3` (different size, so never hashed) renames over February's. The old catalog row, edits and `.xmp` (re-applied by `seed_sidecars`, `ingest_cmds.rs:348`) now sit on a different picture, and if February's card was already cleared the original exists nowhere. (2) One card holds `100CANON/IMG_0001.CR3` and `101CANON/IMG_0001.CR3` in one event (numbering reset, folder rollover, second body); the second overwrites the first, the import says copied=2 and verified, and Delete from card removes both originals. (3) "Make another copy" into an existing backup folder overwrites same-named files there.
- **Fix (recommendation):** Skip only when the existing file's hash matches; otherwise never rename over it: give the incoming file a unique name (`IMG_0001-2.CR3`) and record it, or fail that frame so verified stays false. Detect duplicate filenames within the group before the copy loop. Warn when an un-imported event's destination folder already holds files. Add a test with two subfolders that both hold `IMG_0001`.
- **Verifier:** Both verifiers traced the full path from `runImport` (`ui/main.js:948`) through `commit_temp`'s `fs::rename` to `delete_from_card` and found no guard and no DECISIONS entry; SPEC L-5.8 promises content-based duplicate detection that is not implemented, and the import tests cover only distinct names. Kept CRITICAL: silent, permanent loss from ordinary naming and counter wrap.

Also covers IMP-2 (same mechanism and scenarios, P-C2).
Also covers IMP-3 (same-name events in one year, P-C6; its verifier adds that with verify off a same-size, same-name file is silently "skipped" and counted, so the new shot is never imported).

### HIGH

**IMP-4 · 'Verified' does not check the disk: the fsync error is discarded and the read-back is served from the OS cache** — data-safety · CONFIRMED · found by U20, X04, P07, S01 (×4)
- **Where:** `crates/ingest/src/lib.rs:928` (`writer.sync_all().ok()`), `lib.rs:825-829` (immediate `hash_file(&tmp)`), `lib.rs:1000-1006` (`copy_verified`, same flaw, used by library moves), `app/src-tauri/src/ingest_cmds.rs:399-411`, `docs/architecture/ingest.md:30-36`, `docs/app.md:130-135`
- **What:** A failed flush to the destination is ignored, and the verify step re-hashes the temp right after writing it, so Windows serves the read from the page cache the write just filled. The comparison proves only that memory holds what was streamed, not what reached the media, yet it is the only gate on the irreversible Delete from card. The docs present the cache hit as a benefit.
- **Scenario:** Import to an external USB drive whose cable glitches or which has a bad sector during the flush. FlushFileBuffers fails and the error is dropped, the cached re-read matches, the record says verified, the user deletes the card, and the library copy is short or corrupt on disk.
- **Fix (recommendation):** Propagate the `sync_all` error as a copy failure (one line). For a real media check, re-read uncached (`FILE_FLAG_NO_BUFFERING` with aligned buffers), or re-hash the destination at delete time. Correct `ingest.md` and `app.md` to say exactly what verification compares.
- **Verifier:** Confirmed the dropped error and the plain cached `fs::File::open` read; no test covers sync failure. Rated HIGH, not CRITICAL, because it needs a hardware or transport fault during the flush window.

**IMP-5 · The Delete-from-card guard checks only that the import folder exists, not that the copies are still in it** — data-safety · CONFIRMED · found by X02, U21, X05 (×3)
- **Where:** `app/src-tauri/src/ingest_cmds.rs:405` (also `ingest_cmds.rs:384-411`, `ingest_cmds.rs:158-176` relink, `crates/ingest/src/lib.rs:1035-1043`, `ui/main.js:768`, `ui/main.js:1020-1035`)
- **What:** `ingest_delete_from_card` deletes every path in the webview-supplied `shots` when the record is verified, the filename-only hash matches, and `rec.destination` is a directory. It never checks that each copy is still there with the right size. `ingest_relink` accepts any existing folder and keeps `verified=true`. The dialog always says "They are copied and verified at: <destination>".
- **Scenario:** After a verified import the user moves the files to a NAS and relinks to the wrong (empty or similarly named) folder, or empties the folder in Explorer meaning to re-import. They reinsert the card and press Delete from card; every check passes and the only copies are removed with no Recycle Bin. A variant (X02): swap in a second card with the same `IMG_xxxx` names without rescanning, and its never-imported files at the same paths are deleted.
- **Fix (recommendation):** Before deleting, stat each shot's filename under `rec.destination` and compare its size (about one stat per file). Report how many are missing and name them rather than refusing outright, since rejects may already have been recycled from the destination. Build the deletion list from a server-side rescan, not from the webview.
- **Verifier:** Confirmed the only destination check is `is_dir()` and that relink-to-wrong-folder is reachable from the Open-failure prompt; `docs/architecture/data.md:237` says "Verify before you delete", which the code does not do at delete time. HIGH rather than CRITICAL because each path needs an unusual user action first. Related: TODO #132 (recovery path for unverified imports).

**IMP-6 · Each cold thumbnail decodes the full 45 MP embedded JPEG (443 ms measured) to make a 320 px tile** — perf · CONFIRMED · found by U20, S14, P07 (×3)
- **Where:** `crates/ingest/src/lib.rs:423` (also `lib.rs:415-434`, `lib.rs:425` `to_rgb8`, `lib.rs:441` `thumbnail()`, `lib.rs:540` preview path, `app/src-tauri/src/main.rs:1411-1416` thumb:// cold path, `crates/library/src/lib.rs:281` `cached_signature`, `crates/library/src/subjects.rs:507-509`, `docs/DECISIONS-TO-REVIEW.md:302-305`; rawler-0.6.0 `analyze.rs:234-248`, `cr3.rs:358`)
- **What:** rawler 0.6 gives CR3/CR2/NEF/ARW no thumbnail or preview, so `extract_thumbnail_pixels` falls through to `full_image`, a complete decode of the 8192×5464 JPEG. We then copy it with `to_rgb8` and shrink it with `thumbnail()` (about 117 ms alone). DECISIONS records 443 ms per cold CR3 in release.
- **Scenario:** First open of a never-seen 1,000-frame R5 folder: about 443 s of CPU (measured per frame), about 110 s through the 4 thumb:// permits before the last tile appears. The grouping fingerprint shares the same cache, so the cost is paid about once per frame, not twice. Four concurrent decodes hold about 1 GB of transient buffers (estimated). Imported folders are partly covered by the post-import chore, which still pays 443 ms per frame.
- **Fix (recommendation):** Decode at reduced DCT scale (jpeg-decoder 0.3, already in `Cargo.lock`, supports `scale()` down to 1/8), or decode the small CR3 PRVW box. Estimated 3-5× faster (unmeasured). At minimum use `into_rgb8` and `subjects::box_down` before the final resize. Fix the doc at `lib.rs:335-336` that claims "the camera's own thumbnail (fast…)".
- **Verifier:** Confirmed the rawler fall-through and that nothing records accepting this cost; noted the scan and grid decodes are not additive and that the 4-6× speedup is an estimate (3-5× safer).

**IMP-8 · The 'metadata-only' EXIF pass and the Develop Technical card read the whole raw payload of every CR3/CR2; the EXIF pass also sits ahead of the grouping scan on the shared index pool** — perf · CONFIRMED · found by P03
- **Where:** `crates/ingest/src/capture.rs:211` (also `capture.rs:180-188`, `254-256` docs, `crates/library/src/lib.rs:566-590` `read_exif_under` on index_pool, `crates/library/src/lib.rs:532-557` `load_captures` with no callers, `app/src-tauri/src/library_cmds.rs:1257-1306`, `app/src-tauri/src/main.rs:455-464`, `ui/library.js:746`; rawler-0.6.0 `cr3.rs:250-252`, `lib.rs:208-213`)
- **What:** `raw_metadata()` gets dimensions via `raw_image(.., dummy=true)`, but rawler's CR3 path still allocates and reads the whole compressed raw sample before checking `dummy` (CR2 reads to EOF). So every first visit to a folder reads nearly every byte of every raw. `read_exif_under` also runs on `index_pool`, and `enterCollection` fires it before the scan, so rayon serves the EXIF job before the scan's injected job and "Grouping 0/N" stalls.
- **Scenario:** First open of a 1,300-frame R5 folder: roughly 49 GB read (estimated, about 38 MB per frame), about 20 s on NVMe, about 100 s on SATA SSD, minutes on HDD/USB, with grouping stuck at 0 for most of it. Every newly imported folder pays this, because import does not write dims. The Develop card's extra read is minor (off the window thread, file already warm).
- **Fix (recommendation):** Take dimensions from CR3 CMP1/IFD0 header data (or the catalog or the first real decode), move `read_exif_under` to `chore_pool` or start it after the scan replies, delete `load_captures`, and correct the "no pixel decode / milliseconds" docs.
- **Verifier:** Confirmed the rawler read-before-dummy path, the rayon ordering (the `chore_pool` doc already describes this starvation), and that `load_captures` has no callers; the GB totals are estimates and the page-cache-eviction claim is speculative and should be dropped.

### MED

**IMP-9 · Import copies each file strictly serially (card read, write, fsync, read-back) with no overlap between source reads and destination writes** — perf · CONFIRMED · found by S01, P01, P03, P07, U20 (×5)
- **Where:** `crates/ingest/src/lib.rs:914` (also `lib.rs:764-864` per-file loop, `lib.rs:928` per-file `sync_all`, `lib.rs:827` and `1018-1030` read-back, `lib.rs:799` sequential src/dest hashes on resume, `app/src-tauri/src/ingest_cmds.rs:285-309`)
- **What:** One thread reads 1 MB from the card, hashes, writes, then fsyncs, verifies and renames before the next file's first card read. The card sits idle during each flush and the destination sits idle during each read.
- **Scenario:** 1,300 R5 CR3s (~58 GB): UHS-II at 250 MB/s into a 150 MB/s HDD takes up to ~620 s serially versus ~390 s pipelined; CFexpress into NVMe ~110 s versus ~73 s. These are upper bounds on the saving (estimated): Windows write-back already overlaps part of each file, so the real gain is likely smaller.
- **Fix (recommendation):** A reader thread feeding a bounded channel to a writer/hasher thread, keeping per-file fsync, verify and rename in order before publish. On resume, hash source and destination in parallel.
- **Verifier:** Confirmed no thread, channel or prefetch exists in `import_group` and no decision records serial import as deliberate; one verifier rated it HIGH, the other MED because the import runs off the window thread once per shoot.

**IMP-10 · Renaming an event while it imports is lost from the Library collection name** — correctness · CONFIRMED · found by S01, U21, U23 (×3)
- **Where:** `app/src-tauri/src/ingest_cmds.rs:338` (also `ingest_cmds.rs:246` stale comment, `ingest_cmds.rs:68-88`, `crates/catalog/src/lib.rs:1251-1275`, `ui/main.js:716-722`, `ui/main.js:791-805`)
- **What:** The event title stays clickable during an import. `ingest_set_name` calls `collection_rename`, but the collection row does not exist yet, so the UPDATE matches nothing. At the end `collection_add` uses the name captured at the start, and `ON CONFLICT DO NOTHING` keeps it. The comment at 246-247 claims the opposite (it describes the retired JSON ledger).
- **Scenario:** Start importing "Sunst", fix it to "Sunset" during the copy: the Import screen shows "Sunset", the Library shows "Sunst". S01 also notes a shift-click split stays live during the copy.
- **Fix (recommendation):** Read the event's current name from the names table before `collection_add`; rewrite or delete the stale comment.
- **Verifier:** Traced the div title outside the disable loop, the no-op UPDATE and the `ON CONFLICT DO NOTHING`; renaming again afterwards fixes it.

**IMP-11 · 'Make another copy' is recorded even when it failed, and repeated copies to one folder are counted twice** — correctness · CONFIRMED · found by U21, S01 (×2)
- **Where:** `app/src-tauri/src/ingest_cmds.rs:316` (also `ingest_cmds.rs:311`, `ui/main.js:623-626`)
- **What:** `rec.copies.push(outcome.destination)` runs regardless of `verified` or `failures`, with no dedupe, and the UI counts `copies.length` into the "N extra copies" badge.
- **Scenario:** An extra copy to a nearly full backup drive fails after 300 of 1,800 files. The done panel says "Imported with problems", but from then on the event shows "1 extra copy".
- **Fix (recommendation):** Record a copy only when it verified (or had no failures with verify off), dedupe by canonical path, optionally store per-copy verified state.
- **Verifier:** Confirmed the unconditional push and the badge count; a failed backup reads as made, so MED.

**IMP-12 · After a verified import, frames added to (or removed from) the event can never be imported, and Delete from card is refused** — ux · CONFIRMED · found by U21, S01 (×2)
- **Where:** `ui/main.js:676` (also `ui/main.js:604-607`, `621-622`, `app/src-tauri/src/ingest_cmds.rs:402-404`, `crates/ingest/src/lib.rs:1287`)
- **What:** Event keys leave out the count, so frames shot into the same event within the gap keep the key and `decorate` sets `changed_since_import`. A verified record takes the "imported" layout (Open, Make another copy, Delete only), so there is no way to import the new frames, and Delete fails with "rescan and re-import first", which the UI cannot do. An import made with verify off shows the same dead end: Delete always fails and no Verify action exists.
- **Scenario:** Import "Concert" at intermission, keep shooting within the hour, reinsert the card: a "Card changed since import" warn badge, no way to import the 120 new frames. If the user ignores the badge and formats in camera, those frames are lost.
- **Fix (recommendation):** When `changed_since_import` is set or the record is unverified, offer "Import N new photos"/"Finish import" into `imported.destination` (the copy already skips identical files). Hide Delete from card whenever the backend would refuse it.
- **Verifier:** Confirmed the branch logic and the unactionable error; the user does see a warn badge, so loss needs them to ignore it. A non-obvious workaround (Make another copy into the original folder) copies the frames but leaves the record stale. Related to TODO #132; the changed-event case is not tracked.

**IMP-13 · Import-screen card thumbnails are unversioned and immutable: a second card with the same file paths shows the first card's pictures** — correctness · CONFIRMED · found by U23, S14 (×2)
- **Where:** `ui/main.js:644` (also `ui/main.js:578-583`, `ui/main.js:76-86`, `app/src-tauri/src/main.rs:1359`)
- **What:** The Import screen never calls `noteThumbVersions` for card shots, so `thumbSrc` URLs carry no `&v=`, and thumb:// serves them as `immutable` for 7 days. The webview caches by URL for the life of the page, so the disk cache's correct mtime/size key never reaches the screen.
- **Scenario:** Import card A, insert card B from a second body (or after an auto-reset) at the same drive letter: B's `_MG_0001.CR2` shows A's picture on the screen where the user decides what to import and delete.
- **Fix (recommendation):** Call `noteThumbVersions(shots)` where card groups land, or add size and mtime to card thumbnail URLs.
- **Verifier:** Confirmed `noteThumbVersions` is only called from `library.js`; Delete from card is still guarded by the record and hash, so this is a wrong preview, not data loss.

**IMP-14 · ingest_relink updates the import record and the collection in separate writes; a path conflict leaves them split** — data-safety · CONFIRMED · found by U21
- **Where:** `app/src-tauri/src/ingest_cmds.rs:174` (also `crates/catalog/src/lib.rs:1294`)
- **What:** `import_put` commits the new destination first; `collection_relink` then runs its own transaction, and its UPDATE fails on `UNIQUE(path)` if the new folder is already a collection. The record has moved, but the collection, photos and edits stay on the old path.
- **Scenario:** The user added the moved folder through "Add folder" before relinking from the Import screen: relink errors, the event opens the new folder, and the old collection row with its piles and edits is orphaned.
- **Fix (recommendation):** One catalog transaction (`relink_import(key, new_path)`) that checks for an existing collection at `new_path` first.
- **Verifier:** Confirmed the commit order and the UNIQUE COLLATE NOCASE constraint; also notes relink is a plain sync command running on the window thread.

**IMP-15 · Import Tasks-panel progress stays at 0 / N for the whole copy, and the Verifying bar fills when verification is off** — ux · CONFIRMED · found by S01
- **Where:** `app/src-tauri/src/ingest_cmds.rs:285` (also `app/src-tauri/src/tasks.rs:143-165`, `ui/main.js:1284-1291`, `crates/ingest/src/lib.rs:793-795` and `846-847`, `ui/main.js:700-703`, `ui/main.js:912-914`)
- **What:** The import task is registered with a total but the closure never calls `tasks::progress`, so the Tasks panel reads "0 / N" until done and the bus never gets task/progress for imports. With `verify_after_copy` off, `bytes_verified` still grows, so the Import screen's "Verifying" bar and "verified X of Y" text claim verification that never happened.
- **Scenario:** An 80 GB import shows "Import … 0 / 1797" in the Tasks panel for 20 minutes; with verify off the Import screen says "verified 80 GB of 80 GB".
- **Fix (recommendation):** Pass the task id into the closure and call `tasks::progress` from `on_progress`; when verify is off, hide the Verifying bar and do not count `bytes_verified`.
- **Verifier:** `tasks::progress` has one call site (`library_cmds.rs:704`); `outcome.verified` is correctly false with verify off, so the delete gate is unaffected. Misleading UI only.

**IMP-16 · Device detection spawns `cmd /C vol` twice per card without CREATE_NO_WINDOW (console windows flash in release builds) and parses English-only text** — ux · CONFIRMED · found by U20, P-C6, P-C2 (×3)
- **Where:** `crates/ingest/src/lib.rs:196` (also `lib.rs:181-182`, `lib.rs:203-222`, `app/src-tauri/src/main.rs:5`, `main.rs:1057-1062`, `ui/main.js:551`, `ui/main.js:571`, `ui/main.js:1216`, `ui/main.js:1383`)
- **What:** `vol_output` spawns cmd.exe with no `creation_flags`; the release build is `windows_subsystem="windows"`, so each spawn flashes a console. `volume_label` and `volume_serial` each spawn it. Parsing matches English strings and decodes OEM-codepage output with `from_utf8_lossy`.
- **Scenario:** Two console windows flash per inserted card at startup, on every Rescan, device-chip click and after Delete from card. On German Windows the label becomes the whole localized sentence and the serial is not found, so `volume_id` falls back to the drive letter; event keys embed it, so the same card mounted as F: shows as never imported and unnamed.
- **Fix (recommendation):** Call `GetVolumeInformationW` once per root for both label and serial (no spawn, no locale dependence). At minimum add `CREATE_NO_WINDOW` and run vol once.
- **Verifier:** Confirmed no `creation_flags` here while `main.rs:1057-1062` and `devtools.rs:105` set it for exactly this reason; JW's Windows is English, so the localization part is LOW for him, but the flash is a visible glitch on a common screen.

Also covers IMP-20 (the console flash, P-C6).
Also covers IMP-47 (localized parsing and the drive-letter key fallback, P-C2).

**IMP-17 · Card files outside the extension lists (Canon R5 .HIF HEIF, .CRM raw video, .WAV voice memos) are invisible to import and its counts** — data-safety · CONFIRMED · found by U20
- **Where:** `crates/ingest/src/lib.rs:82` (also `lib.rs:79-83`, `lib.rs:172`, `lib.rs:242`)
- **What:** `scan` and `list_devices` keep only raw, image and mp4/mov/avi files and drop everything else silently. The R5 writes `.HIF` in HDR PQ mode and `.CRM` for raw video; neither appears in events, counts, the import or any warning, yet the event shows imported and verified.
- **Scenario:** An R5 user shoots HDR PQ HEIF or a CRM clip, imports, sees "verified", deletes from card and formats in camera. The HIF/CRM files were never copied and are lost.
- **Fix (recommendation):** Count unsupported files during scan and show them per event or per card ("12 files Storylight can't import"); optionally copy them alongside without cataloguing.
- **Verifier:** Confirmed none of hif/heif/heic/crm/wav is accepted and no warning exists; loss needs an in-camera format plus a less common shooting mode, so MED.

**IMP-18 · Cold thumbnail decodes keep two copies of the 45 MP embedded JPEG (to_rgb8 where into_rgb8 is a move)** — perf · CONFIRMED · found by X07
- **Where:** `crates/ingest/src/lib.rs:425` (also `lib.rs:423-427`, `lib.rs:540-541` and `554-559` `oriented_preview_rgb`, `crates/library/src/lib.rs:1154`, `990-993`, callers `library/src/lib.rs:281`, `app/src-tauri/src/main.rs:1416`, `app/src-tauri/src/mcp.rs:1126`, `1041`)
- **What:** `to_rgb8()` always allocates and converts, and the source DynamicImage stays alive until the block ends, so two 134 MB buffers coexist per decode. `analysis.rs` already uses the free `into_rgb8()`. `oriented_preview_rgb` also rotates the whole 45 MP frame for portrait shots before `get_crop` takes a crop of at most 1600 px.
- **Scenario:** Fingerprinting a fresh 1,797-frame import with 5 index workers plus 4 thumb:// decodes peaks around 2.4 GB versus about 1.2 GB with `into_rgb8` (estimated); the extra convert costs about 50-100 ms per cold frame (estimated). A portrait `get_crop` pays a further 134 MB and about 100-200 ms for the rotate (estimated).
- **Fix (recommendation):** Use `into_rgb8()` in `thumbnail_jpeg_inner`, `oriented_preview_rgb`, `preview_rgb_inner` and `preview_luma_inner`; drop the image before resizing; in `get_crop`, map the rectangle to stored coordinates and rotate only the crop.
- **Verifier:** Confirmed in image 0.24.9 that `to_rgb8` always converts and `into_rgb8` moves; memory doubling is real, CPU figures are estimates. Overlaps the "at minimum" part of IMP-6.

**IMP-19 · Import is one awaited invoke for the whole copy; recovery after a reload relies on string-matching and a 500 ms guess** — sequencing · CONFIRMED · found by U23
- **Where:** `ui/main.js:948` (also `ui/main.js:885-895`, `ui/main.js:967-978`, `app/src-tauri/src/ingest_cmds.rs:203-204`, `ingest_cmds.rs:310-330`)
- **What:** CONTRIBUTING 6b ranks an awaited invoke of slow work as a last resort. The import's result exists only in the invoking page's promise, so a reload needs a separate "resumed" path, an error-text match, and a timing guess; the final record is written after "done" is emitted.
- **Scenario:** (a) The page reloads during a long import: "Finish import" stays enabled, progress repaints, but "done" triggers no rescan and the card stays at "N of N — finishing…" under "This import didn't finish" until a manual Rescan. (b) If the user clicks Finish, the reply is recognised only by `includes("already importing")`; the scan fires 500 ms after "done", but `import_put` runs after `run_blocking` returns, so if a chore holds the writer longer, the scan likely reads the started record and offers Finish again, re-hashing every file (minutes for 30 GB, estimated).
- **Fix (recommendation):** Make completion a message: an import/done bus message carrying the final record, published after `import_put`, which the Import screen listens for on every key. Drop the string match and the `setTimeout(500)`.
- **Verifier:** Confirmed (a) and the string match and race in (b); whether a chore actually holds the writer longer than 500 ms is plausible but not established. Only after a reload mid-import, so MED.

**IMP-21 · A first import that fails before copying anything leaves an 'import didn't finish' record pinned to the unreachable destination** — error-handling · CONFIRMED · found by P-C6, U21 (×2)
- **Where:** `app/src-tauri/src/ingest_cmds.rs:273` (also `ingest_cmds.rs:285-309`, `crates/ingest/src/lib.rs:751-752`, `ui/main.js:604-607`, `ui/main.js:666-675`, `ui/main.js:741`)
- **What:** The started record (destination set, `imported_at` empty) is written before the copy. If `import_group` fails at `create_dir_all` (drive unplugged, unwritable root, typo), the `?` returns with no rollback. After a rescan the event says "Imported, NOT verified" and "Some photos may be missing", and only offers "Finish import" into the dead path; changing the library root does not help.
- **Scenario:** Library root <photo library> with E: unplugged. Import fails with "cannot create …". Later, after changing the root, the event still offers only Finish into E:\…. The way out (Open collection, then "Has this collection moved?", then pick a folder) is not something a user would guess.
- **Fix (recommendation):** Write the started record only after `create_dir_all` succeeds, or roll it back (restore the previous record or delete it) when `import_group` errs with nothing copied. Alternatively, only offer Finish when the destination exists.
- **Verifier:** Confirmed no rollback; the started-record decision (DECISIONS-TO-REVIEW 2026-08-29) covers imports that die part-way, not this zero-copy case. Right after the failure, before a rescan, the stale Import button still works with current settings.

Also covers IMP-31 (same defect, U21; its verifier rated it LOW because the relink prompt is a workaround).

**IMP-22 · Event keys depend on mtime epochs that shift by an hour across DST, so names, imports and merges detach (hypothesis)** — correctness · PLAUSIBLE · found by U20, S01 (×2)
- **Where:** `crates/ingest/src/lib.rs:249` (also `lib.rs:102-105`, `lib.rs:120-123`, `lib.rs:254`, `lib.rs:930`, `lib.rs:1163-1173`, `crates/ingest/src/capture.rs:627-633`, `docs/architecture/ingest.md:20-23`)
- **What:** If Windows converts FAT/exFAT timestamps using the PC's current zone and DST state, then a card scanned before and after a DST change likely yields `start_epoch` values 3600 s apart. The epoch is part of every event key, and lookups are exact, so stored names, merges, splits and import records would stop matching. The shifted time would also move `{dd}` folders near midnight and bake an hour-off mtime into the library file.
- **Scenario:** A September event, imported and named, re-inserted in November after DST ends would likely reappear unnamed and un-imported, with Delete from card unavailable; re-importing would re-hash tens of GB.
- **Fix (recommendation):** Anchor the key on something zone-independent (the first frame's EXIF DateTimeOriginal, or the naive stored timestamp), and also try ±3600 s when matching stored keys. Test on a real card under two DST settings.
- **Verifier:** The code path matches and `capture.rs` records 1,547 frames exactly an hour off on a real card, but the end-to-end case (same card on both sides of a DST change) has not been run, so it stays a hypothesis.

### LOW

**IMP-23 · Clicking a device chip scans the card twice** — perf · CONFIRMED · found by U23, S01, X06 (×3)
- **Where:** `ui/main.js:572` (also `ui/main.js:575`, `ui/main.js:578-587`, `crates/ingest/src/lib.rs:161-189`, `lib.rs:195-222`)
- **What:** The chip handler runs `loadDevices().then(scan)`, and `loadDevices` already ends with `await scan()`, so `ingest_scan` runs twice and both replies render. `loadDevices` also walks every drive's DCIM and spawns `vol` twice per drive. U23 adds that `scan()` has no supersede guard, so a slow reply for card A can land after card B's.
- **Scenario:** One chip click on a 2,000-file USB card costs a device walk plus two card scans, roughly doubling a 1-3 s wait (estimated).
- **Fix (recommendation):** `c.onclick = () => { device = ...; loadDevices(); }`; add a generation guard to `scan()`.
- **Verifier:** Confirmed the double scan and the extra device walk per click.

**IMP-24 · ingest_unmerge is registered but nothing calls it** — refactor · CONFIRMED · found by U21, S01 (×2)
- **Where:** `app/src-tauri/src/ingest_cmds.rs:105` (also `ingest_cmds.rs:104-116`, `app/src-tauri/src/main.rs:1713`, `main.rs:1720`, `ui/library.js:1519`)
- **What:** No UI, MCP or tool caller; undoing a merge goes through `ingest_forget_edits`. It is dead surface that still takes `EVENT_EDITS` and rescans. S01 also notes `ingest_reveal` serves the Library under the `ingest_` namespace.
- **Scenario:** grep finds `ingest_unmerge` only in its definition and the invoke_handler list.
- **Fix (recommendation):** Delete it and `ing::forget_merge` (no other users), or wire it to a UI action.
- **Verifier:** Confirmed only the definition, the `forget_merge` call and the registration exist.

**IMP-26 · ingest_import does catalog writes and the sidecar seed on the async runtime, holding the catalog writer across per-file disk reads** — main-thread · CONFIRMED · found by U21, S01 (×2)
- **Where:** `app/src-tauri/src/ingest_cmds.rs:348` (also `ingest_cmds.rs:262-274`, `311-345`, `app/src-tauri/src/library_cmds.rs:223`, `crates/catalog/src/lib.rs:2601-2616`)
- **What:** `ingest_import` is an `async fn`, so its catalog steps run on a tokio worker rather than `spawn_blocking`. `seed_dir_from_sidecars` takes the writer transaction first and then stats/reads a sidecar per media file, so every other catalog write waits for the walk.
- **Scenario:** Re-importing a Lightroom-managed 4,000-frame folder on an HDD holds the writer for ~1-several s while picks elsewhere stall (estimated); a plain card import costs tens of ms.
- **Fix (recommendation):** Run the post-copy catalog steps in `run_blocking`/`spawn_blocking`; read and parse sidecars before taking the writer, then apply in one short transaction.
- **Verifier:** Confirmed the async fn and the lock-then-read order; card imports rarely carry XMPs.

**IMP-27 · Copy errors are swallowed: sync_all and set_modified failures are ignored, and delete_from_card drops per-file errors** — error-handling · CONFIRMED · found by S01, U20 (×2)
- **Where:** `crates/ingest/src/lib.rs:930` (also `lib.rs:928`, `lib.rs:907`, `lib.rs:953-962`, `lib.rs:1038-1042`, `ui/main.js:1038`)
- **What:** `set_modified(mtime).ok()` silently gives the library file today's date if it fails, and an unreadable source mtime falls back to `now()`. `delete_from_card` drops every remove error and the UI says only "Deleted N files". The temp's mtime is set to the capture time before verify and rename, so another running build's `sweep_stale_temps` could see it as old at once.
- **Scenario:** A share that rejects SetFileTime: every file gets today's mtime and the import still says verified with no failures. A write-protected card: "Deleted 0 files from the card." with no reason.
- **Fix (recommendation):** Push `set_modified`/`sync_all` failures into `failures`; return failed paths from `delete_from_card` and show them; set the mtime after the rename or exempt fresh temps. (The `sync_all` part is the core of IMP-4.)
- **Verifier:** Confirmed; the rescan after delete does make leftover files reappear, and the sweep race is real but rare.

**IMP-28 · No validation of event names or settings: Windows reserved names, gap 0 or NaN** — correctness · CONFIRMED · found by U20, S01, U22, U23, P-C3, P-C2 (×6)
- **Where:** `crates/ingest/src/sanitize.rs:8` (also `crates/ingest/src/lib.rs:1174-1186`, `lib.rs:269`, `ui/main.js:1195-1214`, `ui/index.html:1331`, `app/src-tauri/src/ingest_cmds.rs:38-45`, `crates/catalog/src/lib.rs:1206`)
- **What:** `sanitize_folder_name` handles neither reserved device names (CON, PRN, AUX, NUL, COM1-9, LPT1-9) nor the 255-character component limit. The gap input is not inside a `<form>`, so `min`/`max` are never enforced: an empty field sends `Number("")` = 0, and neither the UI nor `ingest_save_settings` clamps it. A decimal like 90.5 fails i64 deserialisation as an unhandled rejection, the dialog stays open with no message, and the in-memory `settings` already holds the unsaved values.
- **Scenario:** Clearing the gap box and saving splits a 2,000-frame card into roughly one event per distinct second. An event titled over 255 characters fails to import on any Windows; one named "Con" or "Aux" likely fails on Windows 10 (Windows 11 relaxed this, so that part is a hypothesis).
- **Fix (recommendation):** In sanitize, append `_` to reserved stems and truncate on a character boundary to about 200 characters. Round and clamp the gap to [30, 172800] in the UI and in `ingest_save_settings`; assign `settings` only after the save succeeds, and show save errors.
- **Verifier:** Confirmed no form, no clamp, and the early `settings` assignment; the reserved-name failure depends on the Windows version. Edge cases a re-save fixes, so LOW.

Also covers IMP-29 (gap min/max not enforced, U22, U23).
Also covers IMP-46 (reserved and over-long names, P-C2).
Also covers IMP-48 (blank gap saves 0, decimal fails silently, P-C3).

**IMP-32 · imports.destination is stored with native backslashes, contrary to data.md and the pathkey rule** — naming-drift · CONFIRMED · found by U21
- **Where:** `app/src-tauri/src/ingest_cmds.rs:265` (also `ingest_cmds.rs:173`, `316`, `320`, `crates/ingest/src/lib.rs:878`, `crates/catalog/src/lib.rs:1932`, `docs/architecture/data.md:186`)
- **What:** data.md says `imports.destination` uses forward slashes with case kept, and pathkey says to use `from_path` for anything stored. Live writes use `to_string_lossy()` or raw `new_path`, and `import_put` does no canonicalisation, so only migrated rows are canonical and the table holds mixed spellings.
- **Scenario:** New imports show `<photo library>\<collection>\Shoot` while migrated events show `E:/Photography/...`; a future equality check against canonical `collections.path` would miss (currently hypothetical, since collection_add/relink canonicalise their inputs).
- **Fix (recommendation):** Canonicalise in `import_put` (`pathkey::canon_keep_case` for destination and copies) and use `pathkey::from_path` in `import_group`'s outcome.
- **Verifier:** Confirmed backslashes reach storage on Windows; the downstream miss is hypothetical.

**IMP-33 · delete_from_card trusts paths sent by the webview, and ingest_reveal launches any path through explorer** — security · CONFIRMED · found by S01
- **Where:** `app/src-tauri/src/ingest_cmds.rs:411` (also `ingest_cmds.rs:386-388`, `ingest_cmds.rs:414-421`, `crates/ingest/src/lib.rs:1035-1043`)
- **What:** The delete guard checks key, verified flag and a filename-only hash, then deletes whatever `shots[].path` the caller sends; paths are not bound to the hash. `ingest_reveal` runs `explorer <path>` on any string, which launches an `.exe`. Both are local-only but turn any script injection in the UI into file deletion or code execution.
- **Scenario:** Injected script calls `ingest_delete_from_card` with a verified event's key and hash and an arbitrary path, and that file is removed without the Recycle Bin; or calls `ingest_reveal` on a payload `.exe`.
- **Fix (recommendation):** Derive shots server-side from a rescan of the recorded card and reject paths outside the card root (same fix as IMP-5). Make reveal take a known collection path and open only directories or use `/select,`.
- **Verifier:** Confirmed; both need script running in the webview first, so LOW.

**IMP-34 · Example and test headers narrate history and describe a deleted mtime-repair path as live** — comment-rule · CONFIRMED · found by U36
- **Where:** `crates/ingest/examples/capture_times.rs:5` (also `crates/ingest/tests/capture_drift.rs:1-4`, `capture_times.rs:29`, `crates/library/examples/analysis_bench.rs:1-2`, `crates/library/examples/first_pass_bench.rs:12`, `crates/ingest/src/capture.rs:617-623`)
- **What:** `capture_times.rs` narrates a 2026-08-09 one-off rewrite pass and points at stale TODO content; the test header says misclassifying "rewrites the mtime of a file that was correct", but no code rewrites mtimes now (`classify_drift` is diagnostic only). The bench examples describe past passes, and the `--` argument skip in `capture_times` is dead.
- **Scenario:** A builder reading `capture_drift.rs` goes looking for a production path that rewrites originals' mtimes; none exists.
- **Fix (recommendation):** Restate the current purpose (a diagnostic classifier), move the history to commit bb6e436, drop the dead flag skip.
- **Verifier:** Confirmed; `TODO.md` still exists, so the pointer is stale in content, not path.

**IMP-35 · Settings deserializes all-or-nothing and the catalog falls back to defaults silently, so one missing or renamed field resets the library root** — error-handling · CONFIRMED · found by U20, P-C1 (×2)
- **Where:** `crates/ingest/src/lib.rs:1116` (also `lib.rs:1135-1143`, `crates/catalog/src/lib.rs:1196-1206`, `ui/main.js:1195-1204`, `app/src-tauri/src/devtools.rs:63-81`, `ui/library.js:386-389`)
- **What:** Only `store_lightroom_sidecars` has a serde default; `Catalog::settings()` maps any parse error to `Settings::default()` with no log, and Save then writes the form (filled from those defaults) over the stored blob. A build missing a newer field also drops it on save.
- **Scenario:** A field added without `#[serde(default)]`, a branch renaming `gap_secs`, or a corrupt blob: settings quietly read `library_root=""`, Import refuses, and saving Settings overwrites the real template and gap. P-C1's sidecar-flag scenario cannot happen as written (schema v6 blocks older exes); the realistic trigger is dev/worktree builds sharing one catalog.
- **Fix (recommendation):** `#[serde(default)]` at struct level (plus a flattened `extra` map to keep unknown fields), log parse failures, and have `save_settings` merge into the stored object.
- **Verifier:** Confirmed the silent fallback and whole-blob overwrite; the trigger is hypothetical for single-exe use. DevSettings already has a struct-level default.

Also covers IMP-52 (same mechanism plus newer-field loss on save, P-C1; PLAUSIBLE).

**IMP-36 · Ingest calls an event a 'Group', which sits next to the library's 'Grouping' (a pile card)** — naming-drift · CONFIRMED · found by R05
- **Where:** `crates/ingest/src/lib.rs:127` (also `lib.rs:120-124`, `lib.rs:312`, `lib.rs:1191-1274`, `app/src-tauri/src/ingest_cmds.rs:91-150`, `ui/main.js:550-596`)
- **What:** Docs and UI call the import unit an "event", but the code uses `Group`, `GroupAnchor`, `merge_groups`, `split_group`, while the library's unrelated pile card is `Grouping` with `merge_groupings`/`split_grouping`.
- **Scenario:** `merge_groups` (events) and `merge_groupings` (piles) look like the same operation at a glance.
- **Fix (recommendation):** Rename to `Event`, `EventAnchor`, `merge_events`, `split_event`, and `Shot` to the chosen file word.
- **Verifier:** Confirmed; maintainability, not a bug.

**IMP-37 · scan re-stats every file that walkdir already stat'd, and merge/split/unmerge each rescan the whole card** — perf · CONFIRMED · found by U20
- **Where:** `crates/ingest/src/lib.rs:248` (also `lib.rs:171-176`, `app/src-tauri/src/ingest_cmds.rs:101`, `ui/main.js:571`)
- **What:** `scan` calls `fs::metadata` per file although walkdir's `DirEntry` already carries the FindNextFile metadata on Windows (as `list_devices` relies on). Every merge, unmerge, split or forget re-runs a full `ingest_scan`. The chip double-scan is IMP-23.
- **Scenario:** 2,000 files × ~0.3-1 ms per stat on a card reader is about 0.6-2 s per edit (estimated, partly hidden by par_iter).
- **Fix (recommendation):** Use `e.metadata()` from the walk; cache the last scan per volume and re-apply splits/merges in memory for edits.
- **Verifier:** Confirmed; magnitude is a reasonable but unmeasured estimate.

**IMP-38 · Merging an unnamed earlier event with a named later one hides the name: merge_groups' name-keeping is dead code because decorate re-assigns names by the merged key** — correctness · CONFIRMED · found by U20
- **Where:** `crates/ingest/src/lib.rs:1285` (also `lib.rs:310-311`, `lib.rs:326`, `lib.rs:1202`, `app/src-tauri/src/ingest_cmds.rs:59-63`)
- **What:** Splits and merges are applied before `decorate`, so `g.name` is always None when `merge_groups` and `split_group` copy it. `decorate` then looks up the name by the earliest group's key, so the doc's "any stored name survives the merge" holds only when the earliest event was named.
- **Scenario:** 09:00 event unnamed, 14:00 event named "Wedding": the merged event shows untitled and Import asks for a name again; the later event's import record is not shown either.
- **Fix (recommendation):** Apply merges after names are known, or pass the names map to `apply_merges` and store the carried name under the merged key; delete the dead copying lines.
- **Verifier:** Confirmed the ordering; the stored name is not deleted, so an unmerge brings it back.

**IMP-39 · Thumbnails, previews and subject detection ignore EXIF orientations 2, 4, 5 and 7, while the pipeline and stored dimensions handle all 8** — correctness · CONFIRMED · found by S14
- **Where:** `crates/ingest/src/lib.rs:442` (also `lib.rs:553-558`, `crates/library/src/subjects.rs:399`, `crates/ingest/src/capture.rs:216`, `crates/pipeline/src/lib.rs:117`)
- **What:** Thumbnail, preview and subject paths rotate only for 3, 6 and 8; `capture.rs` swaps stored dimensions for 5-8 and Develop applies all 8.
- **Scenario:** A mirrored JPEG with Orientation=5 shows a landscape, unmirrored tile in a portrait cell, and Develop shows it transposed relative to the tile.
- **Fix (recommendation):** One orientation helper covering all 8, called from all three sites.
- **Verifier:** Confirmed; comments admit 5/7 are left as stored but no decision records it. Rare on camera files.

**IMP-40 · Comments and docs narrate history (old bugs, finding numbers, 'used to'), which breaks the comment rule** — comment-rule · CONFIRMED · found by U20
- **Where:** `crates/ingest/src/lib.rs:650` (also `lib.rs:32-37`, `60-63`, `404-406`, `595-596`, `683-684`, `893-895`, `1297-1299`, `1312`, `1349`, `docs/architecture/ingest.md:7`, `ingest.md:31`)
- **What:** Comments such as `thumb_cache_key` ("It used to hash … 6742338 fixed one such caller"), `is_media_path` ("This predicate had five copies"), `copy_to_temp` (the 110 empty stubs) and ingest.md ("this bit us once") describe past behaviour instead of the current contract.
- **Scenario:** Each describes an incident that the project rule says belongs in commit messages.
- **Fix (recommendation):** Reduce each to the current rule and move the history to the commit log.
- **Verifier:** Confirmed at each cited line; maintainability.

**IMP-41 · Folder-template preview differs from the real destination** — correctness · CONFIRMED · found by U23
- **Where:** `ui/main.js:1168` (also `crates/ingest/src/lib.rs:1175-1185`)
- **What:** The JS preview re-implements `destination_for` with `String.replace` (first match only), keeps empty segments, and skips sanitize; Rust replaces all and drops empty segments.
- **Scenario:** Template `{yyyy}/{yyyy}-{mm} {name}` previews `2026\{yyyy}-08 Oak Chorus Prom`; a `//` previews a double backslash.
- **Fix (recommendation):** Ask the backend for the preview (`ingest_destination` with sample values), or use `replaceAll` and filter empty segments.
- **Verifier:** Confirmed; preview-only, but misleading.

**IMP-42 · The import tab's state and functions use generic global names in a script scope shared with library.js** — naming-drift · CONFIRMED · found by R02
- **Where:** `ui/main.js:541` (also `ui/main.js:543-546`, `578`, `591`, `609`, `710`, `1047`)
- **What:** Classic scripts share one global scope; the import tab owns `render`, `scan`, `groups`, `selected`, `expanded`, `settings` while library.js has its own scan and grouping concepts.
- **Scenario:** A builder adds a top-level `let selected` to library.js and the whole script fails to parse; a grep for `scan(` lands on the card reader.
- **Fix (recommendation):** Rename to `cardEvents`, `renderCardEvents`, `scanCard`, `eventHtml`, `wireEvent`, `selectedEvents`, `importSettings`, and move them to an `import.js`.
- **Verifier:** Confirmed; nothing collides today, maintainability hazard only.

**IMP-43 · A running import is labelled 'This import didn't finish' after any re-render that rescans** — ux · CONFIRMED · found by U23
- **Where:** `ui/main.js:666` (also `ui/main.js:666-675`, `716-720`, `app/src-tauri/src/ingest_cmds.rs:262-273`)
- **What:** `importUnfinished()` cannot tell a broken-off import from a running one, and `groupHtml` does not check the `importing` map.
- **Scenario:** During a long copy, press Rescan or merge/split another event: the running event shows the red "didn't finish … may be missing" text beside live progress bars until the import ends.
- **Fix (recommendation):** In `groupHtml`, check `importing.has(g.key)` first and render the running layout.
- **Verifier:** Confirmed the started record makes `importUnfinished` true and `groupHtml` never consults `importing`.

**IMP-44 · 'Open collection' treats any failure as 'the folder moved' and offers a relink** — error-handling · CONFIRMED · found by U23
- **Where:** `ui/main.js:766` (also `ui/main.js:759-783`)
- **What:** The relink prompt sits on a catch wrapping the whole open, not just the missing-folder case.
- **Scenario:** `enterCollection` throws for an unrelated reason; the user is asked "Has this collection moved?", picks a folder, and `ingest_relink` re-roots every catalog row for a collection that never moved.
- **Fix (recommendation):** Offer relink only when `!c.present` (a typed error); report other failures plainly.
- **Verifier:** Confirmed; needs the user to accept a misleading prompt, so LOW.

**IMP-45 · Import-screen actions fail silently: rejected invokes leave the UI unchanged with no message** — error-handling · CONFIRMED · found by U23
- **Where:** `ui/main.js:860` (also `ui/main.js:746-751`, `795-802`, `826-832`, `1204`, `1207-1210`, `551`)
- **What:** Merge, reset, split, rename and settings-save await invokes without try/catch; `scan()` and `runImport` do show their errors.
- **Scenario:** Pull the card and press "Merge into one": the merge bar stays, `selected` is not cleared, and the only trace is an unhandled-rejection log line. A failed dev-settings save is logged and the dialog closes as if it worked.
- **Fix (recommendation):** Wrap these handlers like `scan()`/`runImport` and show the error in the event's note or the dialog; assign `settings` only after success.
- **Verifier:** Confirmed each handler and the global unhandledrejection path.

**IMP-49 · Escape in the event-name editor saves the name, and Enter saves it twice (window-thread command)** — ux · PLAUSIBLE · found by U23, S01 (×2)
- **Where:** `ui/main.js:833` (also `ui/main.js:826-837`, `ui/library.js:2998-3001`, `ui/library.js:3066-3070`)
- **What:** `commit(false)` on Escape calls `render()`, which removes the focused input. If WebView2 fires blur on removal (Chromium historically does), `onblur` likely calls `commit(true)` and saves the text the user meant to discard; on Enter a second `ingest_set_name` (a sync window-thread command) would follow.
- **Scenario:** The user types a wrong name and presses Escape; the wrong name would be saved (and rename the collection if imported).
- **Fix (recommendation):** A `done` flag in `beginRename`, and `input.onblur = null` before `render()`.
- **Verifier:** The sibling `beginLoupeRename` already uses a `settled` flag for this, suggesting it was seen before; `beginGroupingRename` has the same unguarded pattern. Not run.

**IMP-50 · capture_time_rawler and capture_offset skip the looks_like_raw guard the module says rawler needs (hypothesis)** — error-handling · PLAUSIBLE · found by U21
- **Where:** `crates/ingest/src/capture.rs:134` (also `capture.rs:110`, `capture.rs:192`, `crates/library/src/lib.rs:552`, `app/src-tauri/src/mcp.rs:508`)
- **What:** `raw_metadata` refuses files without a raw magic because a corrupt header can make rawler abort the process (#127). `capture_time_rawler` and `capture_offset` run the same sequence without the guard, and the body is copied three times.
- **Scenario:** If rawler's metadata path can allocate from a zeroed .CR2 header, a collection open that reaches `capture_time` (via `load_captures` or `mcp.rs`) would abort the app.
- **Fix (recommendation):** One guarded helper `rawler_meta(p)` (looks_like_raw + PanicQuiet + catch_unwind) used in all three places.
- **Verifier:** Code matches, but the abort could not be shown reachable: TIFF parsing fails at once on zeros and the #127 allocation came from a pixel path; only the BMFF parse of zeros is unknown. The helper is still worthwhile.

**IMP-51 · orientation_of is a public rawler entry point with no panic guard or header check, and every raw thumbnail parses the file twice** — error-handling · PLAUSIBLE · found by U20
- **Where:** `crates/ingest/src/lib.rs:563` (also `lib.rs:442`, `lib.rs:347-351`, `crates/library/src/analysis.rs:311`, `crates/library/src/subjects.rs:501`)
- **What:** Its siblings wrap rawler in PanicQuiet + catch_unwind + looks_like_raw; `orientation_of` calls `get_decoder` and `raw_metadata` bare and is reached unguarded from `analysis.rs:311` and `subjects.rs:501`. Inside the guarded functions, PanicQuiet also mutes panics from our own code. Each raw thumbnail or preview opens and parses the file a second time just for orientation.
- **Scenario:** If a raw whose preview extracts then panics in `raw_metadata`, the analysis chore would likely panic outside any catch_unwind in that function. The second parse adds an estimated few ms per frame.
- **Fix (recommendation):** Guard the raw branch the same way, or have the preview extractors return orientation with the pixels so the file is parsed once.
- **Verifier:** Confirmed the missing guard and the extra parse; could not show a file that decodes cleanly and then panics in `raw_metadata`.

### NIT

**IMP-53 · Two doc comments fused on raw_metadata; the public read_exif has none** — style · CONFIRMED · found by U21
- **Where:** `crates/ingest/src/capture.rs:180` (also `capture.rs:223`)
- **What:** Lines 180-183 are `read_exif`'s old doc sitting on top of `raw_metadata`'s own (184-187); `pub fn read_exif` has no doc.
- **Scenario:** Hovering `read_exif` shows nothing; `raw_metadata` shows two overlapping paragraphs.
- **Fix (recommendation):** Move 180-183 onto `read_exif` and correct its "cheap" claim (see IMP-8).
- **Verifier:** Confirmed.

**IMP-54 · Small doc and code mismatches in Group/crate docs and split_group** — docs-drift · CONFIRMED · found by U20
- **Where:** `crates/ingest/src/lib.rs:135` (also `lib.rs:141`, `lib.rs:291-294`, `lib.rs:3-4`, `lib.rs:1199`, `lib.rs:210`)
- **What:** (1) `content_hash` is documented as a hash of the sorted list but hashes filenames in capture order with no separator. (2) `changed_since_import` says "gained frames" but is true for any difference. (3) The crate doc says Storylight never writes to a source card while `delete_from_card` lives here. (4) `split_group`'s `i < len` guard can never fail. (5) `volume_label` splits at the last " is ", truncating labels containing " is ".
- **Scenario:** A reader trusting the `content_hash` doc expects order-independence that is not there. (The original split-badge example cannot occur: split is only offered for un-imported events.)
- **Fix (recommendation):** Correct the docs (or hash a sorted, separator-joined list as documented) and drop the redundant bound.
- **Verifier:** All five mismatches confirmed; the finding's example scenario is wrong.

**IMP-55 · capture_drift tests leave the 26 h and 60 s boundaries unpinned; one comment misstates the spread** — test-gap · CONFIRMED · found by U36
- **Where:** `crates/ingest/tests/capture_drift.rs:21` (also `crates/ingest/src/capture.rs:626-627`, `capture.rs:638`, `capture.rs:659`)
- **What:** No test pins the 26 h cutoff or the 60/61 s AGREE edge; line 21 says "one hour" where it means one second; `capture.rs` prose says "a couple of seconds" against `NEAR_HOUR_SECS=120` and "3599–3601, every one" against "3599 to 3674".
- **Scenario:** Changing `26 * 3600` to `24 * 3600` passes every test, though 25-26 h zone gaps would then read as copies.
- **Fix (recommendation):** Add assertions at 26 h, 27 h, 60 s and 61 s; fix the wording and reconcile the prose with the constants.
- **Verifier:** Confirmed tests cover only 14 h and 48 h.

**IMP-56 · Counts hand-roll plurals, and some read '1 photos' or '1 files'** — style · CONFIRMED · found by U23
- **Where:** `ui/main.js:1026` (also `ui/main.js:1038`, `632`, `624-626`, `1273`)
- **What:** `plural()` exists (main.js:27-31) but is not used for these counts.
- **Scenario:** Deleting a one-photo event asks "Permanently delete 1 photos from the card?" and reports "Deleted 1 files".
- **Fix (recommendation):** Use `plural(g.count, "photo")`, `plural(n, "file")`, etc.
- **Verifier:** Confirmed 1026 and 1038; 624-626 and 632 hand-roll correctly; 1273 not checked.

### Already tracked, still true

- **IMP-7 · Post-import analysis starts only after the whole import, so the user's first open of the import cold-decodes every frame for grouping** (HIGH, sequencing; found by P03, P07) — TODO #186 (three passes reading the same raws) — CONFIRMED. The "bytes still in the OS cache" premise (`ingest_cmds.rs:349`, `library/src/lib.rs:1217`, DECISIONS:307-317) fails for imports bigger than RAM. Frames the chore already measured are cache hits, so "every frame" is overstated. The proposal (per-file hand-off to a chore right after `commit_temp`, and having `analyse_folder` write the `.sig`) differs from #186's recorded fix and should be added to #186 as an alternative; estimated ~5 min saved on an 80 GB import.
- **IMP-25 · ingest_relink runs on the window thread and rewrites every path-keyed row with a non-sargable substr scan** (LOW, main-thread; found by U21, S01) — TODO #166(d) — CONFIRMED. Rare one-shot; about 10-50 ms of scan (estimated), plus a wait if a chore holds the catalog writer. The "sleeping drive in is_dir" claim does not hold (the user just browsed there). The missing check that the chosen folder holds the event's files is part of IMP-5.
- **IMP-30 · One synchronous ingest_destination call per un-imported event on every render** (LOW, main-thread; found by P02, U23) — TODO #166(d) — CONFIRMED. Sub-ms per call; `ingest_scan` already has name, start and settings and could return the destination in each group.
