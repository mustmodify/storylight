## Catalog, schema and migrations (CAT)

This area is the SQLite catalog crate (`crates/catalog`): the `Catalog`/`CatalogTx` API, the schema ladder in `schema.rs`, the one-shot JSON-ledger migration in `migrate.rs`, sidecar seeding and draining, backups and corruption recovery. It mostly does what it says. The biggest problems are lock scope and query scope. The single writer mutex is held across file I/O and whole-collection batches that the window thread then has to wait for. One collection query reads the whole subtree and shows photos with wrong paths. The docs for the schema rules have also fallen behind the code. Fix first: **CAT-1** (the sidecar seed holds the writer while parsing every .xmp, which freezes the window), **CAT-2** (parent collections show subfolder photos as broken singletons), **CAT-4** and **CAT-5** (relink strands rows and edits), and **CAT-13** (any startup error is treated as corruption).

Note on tracked items: several findings below are only partly or loosely related to an existing TODO or CODE-REVIEW entry (CAT-1, CAT-4, CAT-11, CAT-13, CAT-15, CAT-35). They stay in the severity sections with a **Tracked:** line. Only findings fully covered by an existing reference are listed under "Already tracked, still true".

### HIGH

**CAT-1 · Window-thread catalog writes wait on the writer mutex, which the sidecar seed holds while it reads and parses every .xmp** — main-thread · CONFIRMED · found by P04, S04, S10, X01, X02, P06, P07, P01 (×8)
- **Where:** `crates/catalog/src/lib.rs:2601` (guard taken; read_dir, stat and `xmp::read_sidecar` at 2603-2616 inside the tx); `app/src-tauri/src/library_cmds.rs:223`, `:516`, `:543`; `app/src-tauri/src/ingest_cmds.rs:348`; blocked callers `app/src-tauri/src/main.rs:1020-1030` (develop_save), `:1261-1264` (keymap_set), `:1297-1300` (ui_location_set), `app/src-tauri/src/library_cmds.rs:1205-1216` (record_recent_*), `app/src-tauri/src/ingest_cmds.rs:38-44, 67-88, 157-177`, listed in `app/src-tauri/src/sync_commands.rs:36-44`; UI triggers `ui/library.js:386-389, 428, 582, 738, 792, 802, 3111, 3227`
- **What:** `seed_dir_from_sidecars` takes `Catalog::writer()` and opens one transaction for a whole directory. Inside it, it lists the folder, stats each file and reads and XML-parses each sidecar. Several commands that run synchronously on the window thread (develop_save, record_recent_collection/photo, ui_location_set, keymap_set, ingest_set_name, ingest_save_settings, ingest_relink) take the same plain std mutex, so they block until the seed commits. The parse runs before the freshness check (2616 vs 2632), so every sidecar is re-parsed on every open and every `pile/changed` reload, not just the first time.
- **Scenario:** Open a Lightroom-culled 1300-frame collection. Cached piles paint at once and `library_open` starts the seed. Click Back (rememberLocation → `ui_location_set`) or open a frame (`record_recent_photo`) before it finishes, and the window thread blocks on the mutex. Estimated cost: the window cannot repaint, resize or take input for hundreds of ms to several seconds, longer on USB or NAS. The finders' timings are estimates. The context verifier notes that CRF #21 gives no timing measurement.
- **Fix (recommendation):** List, stat and parse the sidecars with no lock held, then take the writer for one short transaction that does the freshness checks and upserts (this keeps #86's single commit; estimated under 50 ms of hold). Separately, move the sync write commands to an ordered bus receiver, as TODO #166(d) plans.
- **Verifier:** Both passes confirmed. The guard is held at lib.rs:2601-2616 across file I/O, the blocked commands are plain `#[tauri::command]`s on the same mutex, and the race is reachable in normal navigation. HIGH stands as a breach of CONTRIBUTING §6b.
- **Tracked:** TODO #166(d) covers moving the sync writes off the window thread. Holding the lock across file I/O is new.

**CAT-2 · images_of returns the whole subtree and scans every photos row; read_piles turns photos from subfolders into broken singletons of the parent collection** — correctness · CONFIRMED · found by S03, S10 (×2)
- **Where:** `crates/catalog/src/lib.rs:1663` (images_of, 1658-1671); `app/src-tauri/src/library_cmds.rs:458-462`, `:483-498`, `:391-398` (frame_of); contrast `crates/catalog/src/lib.rs:1853` (photo_summary_in), `crates/catalog/src/schema.rs:708-709`
- **What:** `images_of` matches every row whose path starts with `<collection>/`, so it includes photos of nested subfolder collections. `read_piles` turns each image no pile holds into a singleton built with `frame_of(path, &img.filename)`, i.e. `<parent>/<basename>`, a file that does not exist. The predicate `substr(lower(path),...)` also cannot use the `UNIQUE(path)` index. Every other collection-scoped query uses direct children only. The filename-keyed `cap_by` map can also let a same-named subfolder file overwrite a parent frame's capture time.
- **Scenario:** `2025` holds loose photos and the subfolder `Aruba` (both are registered collections). Once Aruba has been opened, opening `2025` lists every Aruba frame as an ungrouped singleton at `2025/<name>`, with no thumbnail. Flags or pile edits on those frames target a nonexistent path. A rescan produces the same list. Perf (estimated): a full scan of the photos table with `lower()` on each row, tens of ms per call at large catalog sizes.
- **Fix (recommendation):** Select by `collection_id`, or use photo_summary_in's sargable `[prefix, prefix_upper)` range plus `instr(substr(path, len+1), '/') = 0`. Add a test with a nested collection.
- **Verifier:** Both passes confirmed. The path was traced from library_open, scan and pile mutations through images_of and frame_of. The nested layout exists in JW's library. HIGH, not CRITICAL, because no route writes the wrong paths back without the user acting on a phantom frame.

### MED

**CAT-3 · The rule for content columns (EDITED_BY / STAMPED.content) is obsolete: v14 owns the photos_edited trigger, and following the docs changes nothing** — docs-drift · CONFIRMED · found by R03, U11, S10 (×3)
- **Where:** `crates/catalog/src/schema.rs:400` (EDITED_BY), `:295-301` (STAMPED), `:665-670` (v14 trigger); `docs/architecture/data.md:127-129, 134`; `ARCHITECTURE.md:91`
- **What:** The docs tell a builder to add a new content column to EDITED_BY so edits stamp `edited_at`. EDITED_BY is read only by v6, which never re-runs on an existing catalog. v14 recreates `photos_edited` with its own literal column list, and EDITED_BY still lists columns that v14 removed. Following the docs therefore changes no live trigger.
- **Scenario:** A builder adds `photos.rating` and appends it to EDITED_BY. Rating edits never bump `edited_at`, so the drain's CAS can clear a newer rating and an older Lightroom sidecar can overwrite one.
- **Fix (recommendation):** Change the docs to say a content-column change needs a new migration that drops and recreates `<table>_edited`. Make EDITED_BY match v14 or mark it as v6's historical input. Add a test that reads the trigger SQL from `sqlite_master`.
- **Verifier:** EDITED_BY is read only by v6_edited_at. v14 recreates the trigger from its own literal list. No test checks the trigger SQL.

**CAT-4 · collection_relink strands or skips rows (UPDATE OR IGNORE, a UNIQUE abort after the import record has already changed) and leaves cover, recents, undo and grouping keys at the old path** — correctness · CONFIRMED · found by U09, S10, U35 (×3)
- **Where:** `crates/catalog/src/lib.rs:1286` (also 1294-1297, 1300-1316); `app/src-tauri/src/ingest_cmds.rs:158-177`; `crates/catalog/src/schema.rs:667`; `app/src-tauri/src/mutations/name.rs:3-5`; `crates/catalog/tests/schema_ladder.rs:243`
- **What:** (1) Re-rooting photos, develop_edits and recents uses UPDATE OR IGNORE, so a row that already exists at the new path leaves the old row (with its flag or edit) stranded under the dead folder. (2) If the new folder is already a registered collection, `UPDATE collections SET path` fails on UNIQUE after `ingest_relink` has already committed `import_put`, which leaves a half-update. (3) cover_path, the collection's own recents row, last_change, history paths and name keys are not re-rooted. (4) `path` is a content column, so every moved photo's `edited_at` is bumped, and older Lightroom sidecars then look stale to the seed.
- **Scenario:** JW moves `E:/Shoot` to `F:/Archive/Shoot` and opens the new folder before relinking. The relink either fails on UNIQUE with the import half-updated, or leaves every flagged `e:/shoot/*` row in place, so the flags are invisible in the moved collection. The cover is blank, and Ctrl+Z on a pre-move flag re-creates a ghost row under the old path. Lightroom flags written before the relink are then never seeded.
- **Fix (recommendation):** Do the import update and the relink in one transaction. Merge into an existing target row instead of ignoring it. Re-root cover_path, recents, last_change and history in the same transaction. Set `edited_at` explicitly so the trigger does not bump it.
- **Verifier:** All four points traced: OR IGNORE at 1303-1315, UNIQUE NOCASE on collections.path with import_put committed first, the missing re-roots, and `path` in v14's OF list. MED because the path is rare and rows are stranded, not deleted.
- **Tracked:** Only ingest_relink running synchronously on the window thread is in TODO #166(d).

**CAT-5 · Sidecar seeding stores develop_edits.path in keep-case form, so relink's case-sensitive prefix match strands those edits; the test's lowercasing hides it** — correctness · CONFIRMED · found by S03, S04, U35 (×3)
- **Where:** `crates/catalog/tests/migration.rs:286`; `crates/catalog/src/lib.rs:2617`, `:2669-2683`, `:1300-1316`; `docs/architecture/data.md:183-187`
- **What:** The seed builds `path = pathkey::from_path(&media)` (keep-case) and uses it for the develop_edits lookup and insert, which breaks the documented lowercase invariant. Equality lookups still work because the column is NOCASE. Relink's `substr(path,1,length(?1)) = ?1` compares with BINARY collation, so a keep-case row never matches. The test lowercases both sides and reads back through the canonicalising `develop_get`, so it cannot catch this.
- **Scenario:** A folder with 300 Lightroom-edited raws is seeded with keys like `E:/Photography/2026/Shoot/_T1A8902.CR3`. After a relink, photos and canonical edits move, but those 300 edits stay under the dead path. Develop shows them unedited unless the sidecars at the new location re-seed them.
- **Fix (recommendation):** Use the already-computed canonical `key` for the develop_edits lookup and insert. In the test, assert that the stored path equals the canonical key without lowercasing it first.
- **Verifier:** Root cause at lib.rs:2617. The substr comparison uses BINARY collation. Nothing re-lowercases keys after v3. Impact is reduced because re-seeding from a moved sidecar usually recovers the edit.

**CAT-6 · Per-photo upserts rewrite unchanged photo rows twice (UPSERT plus stamp trigger) and look up the collection with a full scan** — perf · CONFIRMED · found by U10, P04, U09 (×3)
- **Where:** `crates/catalog/src/lib.rs:2849` (photo_id, 2848-2867), `:2873-2921` (set_members), `:868-887` (load_image), `:1323-1329` (collection_for_photo), `:3018-3042` (set_positions_in), `:651-664` (set_order); `crates/catalog/src/schema.rs:388-393, 459-466, 685-687`
- **What:** `photo_id` always runs `DO UPDATE SET collection_id=COALESCE(..), filename=excluded.filename`, which rewrites the whole row (including its exif and stats blobs) even when nothing changed. `photos_stamp_update` then writes it again, because a no-op SET still fires AFTER UPDATE. `load_image` does the same. `collection_for_photo` uses `rtrim(lower(path),'/') = ?`, a full scan of collections, once per row. `set_positions_in` rewrites every position, and `set_order` is O(n²).
- **Scenario:** Persisting a 4000-frame grouping. Measured by the finder (synthetic, 40k-row catalog): the upsert pattern costs 225-783 ms and adds 3.3-13.5 MB to the WAL, against 24-30 ms for select-then-insert. `collection_for_photo` costs about 180-290 ms over 4000 rows. All of that time is spent holding the writer lock.
- **Fix (recommendation):** Add `WHERE photos.filename IS NOT excluded.filename OR photos.collection_id IS NULL` to the DO UPDATE (and the same in load_image). Resolve the collection id once per batch through the index. Set `updated_at` explicitly in bulk statements. Write only changed positions, and use a HashSet in set_order.
- **Verifier:** The mechanisms are real (double write, unindexable lookup, unconditional position rewrite, O(n·m) contains). The measured timings were not reproduced.

**CAT-7 · backup_rotate shifts the backups before VACUUM INTO succeeds, and backups are taken only on a clean exit** — data-safety · CONFIRMED · found by X04, S02 (×2)
- **Where:** `crates/catalog/src/lib.rs:2699` (2696-2707); `app/src-tauri/src/main.rs:1765-1768`
- **What:** Rotation deletes bak3 and renames bak2→bak3 and bak1→bak2 (errors ignored) before `VACUUM INTO bak1`. A VACUUM that fails or is cut off leaves bak1 missing or partial after a good generation has already been dropped. Backups run only in `RunEvent::Exit`, so after kills, crashes or shutdowns bak1 can be weeks old with no sign of it.
- **Scenario:** Three exits on a full disk: each deletes the oldest good backup, and after the third no catalog backup is left. A cut-off exit leaves a partial bak1 that later exits rotate down as if it were good.
- **Fix (recommendation):** VACUUM INTO a temp name, quick_check it, and rotate and rename only on success. Also take a daily backup as a lowest-priority chore, and show its age in System Health.
- **Verifier:** Confirmed at lib.rs:2696-2707, with one overstatement corrected: on Windows `rename` replaces an existing target, so a locked bak2 blocks backups only while the lock lasts, not "from then on". The only test checks only that bak1 exists.

**CAT-8 · The v1 arm (lib.rs SCHEMA) is edited as the 'current base shape', against the never-edit-an-arm rule** — refactor · CONFIRMED · found by U09, U11 (×2)
- **Where:** `crates/catalog/src/schema.rs:24`, `:95-97`, `:336-340`, `:538-541`; `crates/catalog/src/lib.rs:62-144`
- **What:** Arm 1 runs `super::SCHEMA`, and that text has gained columns since v1 shipped (timestamps with NOT NULL DEFAULT, edited_at, draft, captured_at). Fresh and migrated catalogs therefore differ in column nullability and defaults. SCHEMA still creates `pile_members`, which v14 drops. No test compares a fresh catalog's shape with a migrated one.
- **Scenario:** This has already caused one data-loss bug (the v9 rebuild at schema.rs:538-544: older catalogs lacked the new DEFAULT, so first develop edits failed). The next column change in SCHEMA without a matching migration will pass the mostly-fresh test suite and fail on upgraded user catalogs.
- **Fix (recommendation):** Freeze SCHEMA as the literal v1 text, or document that it may only gain what a later arm also adds idempotently. Add a test that migrates a v1 fixture and compares columns, NOT NULL, defaults and trigger SQL with a fresh catalog. Drop `pile_members` from SCHEMA, with v14's SELECT guarded on the table existing.
- **Verifier:** Confirmed, including v9's own "current base shape" wording. The "different trigger firing" claim is weak, because fresh catalogs also run v5/v6. MED for maintainability drift with a precedent bug.

**CAT-9 · Background passes commit a whole collection in one transaction and hold the single writer, so user flags wait** — perf · CONFIRMED · found by P04
- **Where:** `crates/catalog/src/lib.rs:1686` (set_exif_rows), `:1697` (set_stats_rows), `:1675` (load_images); `app/src-tauri/src/library_cmds.rs:1290, 1351, 376-379`; `app/src-tauri/src/mutations/flag.rs:79`
- **What:** The EXIF, stats, load and draft-pile writes each commit a whole collection in one transaction on the only write connection. `flag/set`, `pile/update` and `develop/set` need the same std mutex, which has no priority, against docs/async.md's priority order and the flag path's 20 ms budget.
- **Scenario:** First open of a 4000-frame collection, with the user culling at once. A P press during a stats commit waits for the whole commit. Measured by the finder (synthetic): 336-528 ms for stats, 368-695 ms for load_images, 309-783 ms for replace_draft_piles. With chunks of about 200 rows, each hold would be roughly 15-40 ms (estimated).
- **Fix (recommendation):** Chunk the bulk writers (for example 200 rows per transaction) and release the lock between chunks. The draft-pile persist can chunk per pile.
- **Verifier:** Mechanism checked. Timings not reproduced. Flag commands are async, so this is added latency, not a blocked window thread.

**CAT-10 · sidecar_state reads the flag/edit before reading edited_at, on separate connections, so the drain's compare-and-swap can mark a newer change clean** — data-safety · CONFIRMED · found by S10
- **Where:** `crates/catalog/src/lib.rs:2533` (photo_flag_label), `:2534` (develop_get), `:2535-2549` (stamps), `:2566-2583` (sidecar_mark_clean); `app/src-tauri/src/main.rs:192-205`
- **What:** The state and the `edited_at` stamps are read in separate autocommit snapshots on different pooled readers, state first. A change that commits between the two reads gives an old state paired with the new stamp. The drain then writes the old state to the XMP, and `sidecar_mark_clean`'s `edited_at=?` check passes and clears `xmp_dirty`.
- **Scenario:** The drain reads flag = pick for X. JW re-flags X as reject before the stamp read. The sidecar gets "pick" and is marked clean, and it stays wrong indefinitely: Lightroom sees pick, and a rebuild re-seeds pick. The window is sub-millisecond, so this is rare but silent.
- **Fix (recommendation):** Read the state and the stamps in one statement, or in one read transaction on one reader. At minimum, read the stamps first so a race can only leave the row dirty, never clean.
- **Verifier:** Confirmed: three separate reader handles with no read transaction, and the CAS passes with the newer stamp.

**CAT-11 · Catalog vs CatalogTx: the same writes exist twice with separate SQL, and develop_write has already lost develop_set's corrupt-row backup** — refactor · CONFIRMED · found by R01
- **Where:** `crates/catalog/src/lib.rs:681` (CatalogTx::develop_write), `:2435` (develop_set), `:723` vs `:1965` (set_name ×2), `:706` vs `:1239` (set_cover vs collection_set_cover), `:672` vs `:2417` (develop_params vs develop_get); `app/src-tauri/src/mutations/develop.rs:78, 147`; `app/src-tauri/src/main.rs:1027`
- **What:** `CatalogTx::develop_write` is documented as "the same write as Catalog::develop_set" but skips develop_set's stash of an unparseable row into `develop_corrupt_backup:`. `set_name` and the cover write are duplicated verbatim. `collection_set_cover` has no callers. The two halves use different names for the same operations.
- **Scenario:** A develop row is corrupt after a crash and the user undoes or redoes a Develop step. `step()` reads the row as defaults and `develop_write` overwrites the corrupt JSON with no backup. A future fix to one copy of set_name or the cover SQL silently misses the other.
- **Fix (recommendation):** Make every Catalog convenience method a one-line `self.transaction(|tx| tx.x(..))` wrapper, as set_flag already is. Move the corrupt-row stash into `develop_write`. Delete `collection_set_cover`. Use one name per operation.
- **Verifier:** Core claims hold. Refuted part: the draft-pile and update_pile citations are already one-line wrappers, not duplicates. Additional point: develop_set's stash and write are two separate autocommit statements.
- **Tracked:** Related to CODE-REVIEW-FINDINGS #31 / TODO #104 (same pattern, different file).

**CAT-12 · data.md schema section is two versions behind: says v12/'current is 13, next is v14+', and lists the retired sharpness cache** — docs-drift · CONFIRMED · found by R03
- **Where:** `docs/architecture/data.md:144` (also :42, :38); `docs/SPEC.md:290`; `crates/catalog/src/schema.rs:30`; `crates/library/src/analysis.rs:139`
- **What:** data.md says the current version is 13 and the next migration is v14+, and the heading says v12. `CURRENT_VERSION` is 14 and v14 has shipped. The table list omits `history` and `last_change`. The on-disk table still describes `sharpness\<blake3>.txt`, but the store is now `analysis\<hash>.json` and the .txt is read only as a legacy fallback. SPEC:290 says v12.
- **Scenario:** A builder taking "a new migration is v14+" literally adds a second `14 =>` arm. Rust only warns about an unreachable pattern, and the new migration never runs. This is speculative, since the existing 14 arm sits right next to it.
- **Fix (recommendation):** Update the heading and :144-145 to v14 / "next is v15+". Add `history` and `last_change` lines. Replace the sharpness row with the analysis cache plus a note on the legacy fallback. Update SPEC:290.
- **Verifier:** Each mismatch exists as stated. The duplicate-arm scenario is possible but speculative.

**CAT-13 · Catalog open treats any quick_check error as corruption, ignores a failed rename, and deletes the -wal** — data-safety · PLAUSIBLE · found by X04, U09, S02, S10, X03, X05, X02, U13 (×8)
- **Where:** `crates/catalog/src/lib.rs:1059` (open_at 1057-1073), `:1150-1159` (integrity_ok), `:1062` (`let _ = rename`), `:1063-1067` (wal/shm removed), `:1068-1071` (note), `:1143-1145`; `app/src-tauri/src/main.rs:1538-1541`
- **What:** `integrity_ok` returns Err for open errors, SQLITE_BUSY (its connection has no busy_timeout) and I/O errors as well as a real non-"ok" verdict, and `open_at` treats all of them as corruption. It ignores a failed rename and then deletes the -wal and -shm unconditionally. The recovery note says "integrity_check" (the code runs quick_check) and says the file was set aside even when the rename failed.
- **Scenario:** The most plausible harm: a transient open or I/O error at launch renames the live catalog away and the app starts on an empty one, so piles, names, order, history and import records drop out of the live file. Nothing offers recovery (see TODO #87). Losing WAL data is less likely than the finders suggest: closing the check connection usually checkpoints and deletes the WAL itself, and SQLite's Windows VFS retries sharing violations.
- **Fix (recommendation):** Treat only SQLITE_CORRUPT, SQLITE_NOTADB or a non-"ok" verdict as corruption, and surface other errors as a startup error. Set busy_timeout on the check connection. Rename -wal and -shm with the main file instead of deleting them. Abort if the rename fails. Fix the message text.
- **Verifier:** The reproduce pass rated it plausible. The code matches exactly, but the data-loss preconditions are rare: the app is single-instance, and BUSY needs a second opener such as a dev example. The context pass confirmed the misclassification and the message mismatch and calibrated it to MED.
- **Tracked:** Related to, but not the same as, TODO #87 (corruption recovery is silent).

**CAT-14 · A panic inside any catalog transaction poisons the writer mutex, after which every catalog write panics until restart** — error-handling · PLAUSIBLE · found by S08, U09, S10 (×3)
- **Where:** `crates/catalog/src/lib.rs:1165` (writer), `:1523-1530` (transaction); `crates/bus/src/lib.rs:442-443`; `app/src-tauri/src/main.rs:1610-1641`; `crates/catalog/src/migrate.rs:47`
- **What:** `writer()` is `lock().expect("catalog mutex poisoned")`, and `transaction()` runs caller closures while holding the guard. If a closure panics, the bus catches it and the app keeps running, but every later write panics. The connection is still consistent, because rusqlite rolls back on drop, so recovering the guard would be safe. No panicking closure has been found. This is about how far one bug would spread.
- **Scenario:** If one mutation closure panics once, every later pick, edit and pile change would fail. develop_save would panic on the window thread, and the sidecar drain thread would likely die, until the user restarts. Edits made in between would be lost.
- **Fix (recommendation):** Use `lock().unwrap_or_else(|e| e.into_inner())` for the writer, and log once when poisoning is recovered.
- **Verifier:** The mechanism is real: no panic=abort, and the bus catches the panic. The trigger is hypothetical. The read-pool half is weak, because its lock covers only code that cannot panic and its Drop already tolerates poisoning.

### LOW

**CAT-15 · Doc comments are misattached, duplicated or wrong in schema.rs and lib.rs** — style · CONFIRMED · found by U09, P04, U10, U11, S10 (×5)
- **Where:** `crates/catalog/src/schema.rs:536-553` (v9 doc on v10_exif; `v9_develop_edits_default` at :797 has none); `crates/catalog/src/lib.rs:1277-1278`, `:1333-1335`, `:2037-2042`, `:2061-2066`, `:2242-2244`, `:1342-1343`, `:1360-1365`, `:1080`
- **What:** Several rustdoc blocks sit on the wrong item or are left over from older functions. flags_under's doc is on set_decode_error. collections_with_ids carries piles_all's text and says "row ids" but returns uuids. piles_with_ids says "kept piles" but returns all of them. There is a duplicated first line at 1277. Several accessors canonicalise an already-canonical path a second time.
- **Scenario:** Hovering v10_exif shows the v9 rebuild rationale first. A caller relying on piles_with_ids for "kept piles" would show draft suggestions as kept.
- **Fix (recommendation):** Move or delete the stray lines (put schema.rs:536-553 directly above `fn v9_develop_edits_default`), and drop the redundant canon calls.
- **Verifier:** All verified.
- Also covers CAT-52.
- **Tracked:** CODE-REVIEW-FINDINGS #29/#31 cover nearby duplication, not these.

**CAT-16 · Catalog comments narrate history ('used to', old bugs, finding numbers) instead of current behaviour** — comment-rule · CONFIRMED · found by U10, P04, U09, U11, S10 (×5)
- **Where:** `crates/catalog/src/schema.rs:3-7`; `crates/catalog/src/lib.rs:4-7`, `:866`, `:1280-1285`, `:2246-2249`, `:2595-2600`, and the other listed sites; `crates/catalog/src/migrate.rs:37-39`; `app/src-tauri/src/library_cmds.rs:362-364`; `crates/ingest/src/pathkey.rs:22-25`
- **What:** Many comments describe earlier behaviour ("used to autocommit", "This was three independent commits", "the scan used to overwrite it", finding numbers). Under the project rule, history belongs in commit messages. Migration-arm docs that describe the input shape a migration consumes are fine.
- **Scenario:** schema.rs:3-7 opens the module with CODE-REVIEW #12's old bug instead of what the ladder does. lib.rs:2595-2600 describes a per-row autocommit design that no longer exists.
- **Fix (recommendation):** Rewrite each comment to state the current behaviour and its reason.
- **Verifier:** Verified examples at each cited site. They conflict with the comments-describe-current-only rule.

**CAT-17 · meta_get reads through the write lock, so the keymap, last location and MCP tools/list wait behind long write transactions** — perf · CONFIRMED · found by U09, S10, P04, P06 (×4)
- **Where:** `crates/catalog/src/lib.rs:1178` (1178-1182; rule at 943-947, 1168-1171); `app/src-tauri/src/main.rs:1257-1259, 1293-1295`; `app/src-tauri/src/devtools.rs:63-70`; `app/src-tauri/src/mcp.rs:84`
- **What:** `meta_get` is a plain SELECT but goes through `self.writer()`, against the crate's own rule that reads use the pool. keymap_get, ui_location_get, dev_settings_get and every MCP tools/list queue behind any write transaction.
- **Scenario:** The Library restores its location, or an MCP session lists tools, during a seed or bulk commit. A ~10 µs lookup waits for the full hold (hundreds of ms, or seconds behind CAT-1's seed; estimated).
- **Fix (recommendation):** Use `self.reader()` in meta_get.
- **Verifier:** Confirmed against the rule at :943-947. The size of the wait is unmeasured, hence LOW.

**CAT-18 · edited_at is bumped by writes that are not sidecar content (decode_error, v14 photo inserts), which can mask an unseeded Lightroom sidecar** — correctness · CONFIRMED · found by U09, U11, S04, S14 (×4)
- **Where:** `crates/catalog/src/schema.rs:667`, `:757-763`; `crates/catalog/src/lib.rs:1348-1352`, `:2632`; `app/src-tauri/src/main.rs:1427`; `app/src-tauri/src/library_cmds.rs:1586`
- **What:** `photos_edited` fires on UPDATE OF decode_error (and on path, mtime and size). `set_decode_error` does not set `edited_at`, so recording or clearing an error stamps it to now, even for a no-op SET. v14's inserts of member photo rows take the default `edited_at` (migration time) instead of 0. Either makes an older Lightroom sidecar look stale to the seed.
- **Scenario:** Lightroom re-flags IMG_7 while Storylight is closed. A thumbnail decode of IMG_7 fails before its collection is opened, which bumps `edited_at`. The seed then skips the sidecar and the Lightroom flag never arrives.
- **Fix (recommendation):** In a new migration, remove decode_error (and the unused mtime, size, path) from the trigger's column list. Have v14-style inserts pass `edited_at=0`.
- **Verifier:** Confirmed at schema.rs:667, lib.rs:1349-1350 and the seed check at 2631. The sequence that triggers it is narrow.

**CAT-19 · Import records store native backslash paths, against the pathkey rule and the schema v3 normalisation** — naming-drift · CONFIRMED · found by S01, S10 (×2)
- **Where:** `app/src-tauri/src/ingest_cmds.rs:265` (also :173); `crates/ingest/src/lib.rs:878`; `crates/catalog/src/lib.rs:1932`; `crates/catalog/src/schema.rs:160-176`; `docs/architecture/data.md:186-188`
- **What:** New imports store `dest.to_string_lossy()`, and relink stores the raw picker path, so `imports.destination` mixes `/` (rows migrated by v3) and `\` (new rows). Every current consumer re-canonicalises, so the problem is latent.
- **Scenario:** A future join of imports to collections on path matches only the pre-v3 rows.
- **Fix (recommendation):** Store `pathkey::from_path(&dest)` in both records and in ImportOutcome, and add a test.
- **Verifier:** Confirmed. import_put writes the value verbatim. No current consumer joins on it.

**CAT-20 · decode_errors_under still uses a full-table substr(lower(path)) scan** — perf · CONFIRMED · found by U09, S14 (×2)
- **Where:** `crates/catalog/src/lib.rs:1392` (1389-1407); compare `:1411-1427`; `app/src-tauri/src/library_cmds.rs:1564`
- **What:** decode_errors_under evaluates `substr(lower(path),1,len)` on every photos row, while flags_under and its siblings use the sargable prefix range. Paths are already lowercased, so the range form gives the same result.
- **Scenario:** On a 100k-photo catalog, about 20-50 ms per call instead of under 1 ms (estimated).
- **Fix (recommendation):** Use the same `prefix_upper` range as flags_under.
- **Verifier:** Confirmed. The magnitude estimate is reasonable.

**CAT-21 · v3's comment says duplicates are dropped, but UPDATE OR IGNORE leaves the conflicting row unconverted** — data-safety · CONFIRMED · found by U11, S10 (×2)
- **Where:** `crates/catalog/src/schema.rs:164` (also 167-169, 175-184)
- **What:** The comment says "keep the first and drop the rest", but UPDATE OR IGNORE leaves the colliding row with its old backslashed or mixed-case path. If both spellings existed, the leftover row and its flag or edit can never match a canonical lookup. v3 has shipped and cannot be edited.
- **Scenario:** A pre-v3 catalog with both `E:\Shoot\x.cr3` (flag=1) and `e:/shoot/x.cr3` keeps a ghost row whose pick is invisible. The drain still lists it as dirty.
- **Fix (recommendation):** Fix the comment. If real catalogs contain such rows (check with `WHERE path LIKE '%\%'`), add a cleanup migration that merges them.
- **Verifier:** Confirmed in the code. Whether any real catalog has such rows is unverified.

**CAT-22 · v5 backfills recents.created_at from viewed_at, which is milliseconds; the test enshrines this with a unit-ambiguous fixture** — correctness · CONFIRMED · found by U11, U35 (×2)
- **Where:** `crates/catalog/tests/timestamps.rs:284` (also 263-266); `crates/catalog/src/schema.rs:258, 284, 428-430`; `crates/catalog/src/lib.rs:2350-2352`; `crates/catalog/src/migrate.rs:177-185`
- **What:** `recents.viewed_at` is written with `now_ms()`. v5 copies it into `created_at`/`updated_at`, so pre-v5 recents rows hold milliseconds where seconds are expected (around year 57,900). The test's `viewed_at=12345` looks like seconds and locks the bug in.
- **Scenario:** `SELECT created_at FROM recents` returns about 1.76e12 for old rows. Anything that reads it as unix seconds gets a far-future date. Nothing reads it today, so the impact is latent.
- **Fix (recommendation):** Add a migration step `UPDATE recents SET created_at=created_at/1000 WHERE created_at > 100000000000` (and the same for updated_at), and use a real millisecond value in the fixture.
- **Verifier:** Confirmed. The only /1000 conversion is for develop_edits.

**CAT-23 · Library-root breadcrumb written non-atomically and errors ignored** — data-safety · CONFIRMED · found by U09
- **Where:** `crates/catalog/src/lib.rs:1217`; `:2759-2765`
- **What:** The breadcrumb is the only input to the corruption rebuild, but it is written with `fs::write` (truncate, then write) and the error is discarded.
- **Scenario:** A power loss while saving settings leaves `library-root.txt` empty. A later corruption rebuild registers no collections and the user sees an empty library.
- **Fix (recommendation):** Write to a temp file and rename, and log failures.
- **Verifier:** Confirmed. It needs a crash during the write followed by a later rebuild.

**CAT-24 · Dead or duplicate catalog API: collection_set_cover, update_pile_images, collection_row** — refactor · CONFIRMED · found by U09
- **Where:** `crates/catalog/src/lib.rs:1239`, `:1628-1635`, `:162`, `:667-669`, `:706-712`; `crates/library/src/lib.rs:58`
- **What:** `collection_set_cover` has no callers and bypasses undo history, unlike `CatalogTx::set_cover`. `update_pile_images` is used only by a test and bypasses history and last_change, yet the docs still name it as the handle to use. `collection_row` is a pub alias of the private `collection_id`.
- **Scenario:** A new caller, such as an MCP tool, follows the docs to these methods. Its changes can't be undone, and the undo conflict check misses them.
- **Fix (recommendation):** Delete both methods (port the test to update_pile), point the docs at `CatalogTx::update_pile`, and fold `collection_id` into `collection_row`.
- **Verifier:** Grep confirms no production callers and the stale doc references.

**CAT-25 · A cleared decode error is stored as '' and the thumb handler treats it as known-bad forever; recording an error also bumps edited_at** — correctness · CONFIRMED · found by S10
- **Where:** `crates/catalog/src/lib.rs:1357` (1357-1369; also 1348-1352); `app/src-tauri/src/main.rs:1406`, `:1427`; `app/src-tauri/src/library_cmds.rs:1586`
- **What:** library_recycle_file clears the error with `""`. `decode_error()` returns `Some("")` for that row, and `thumb_response` short-circuits on any Some, so the file never gets a thumbnail again, despite the comment promising it will be re-probed. The edited_at bump is the same issue as CAT-18. The write also runs on a tokio worker.
- **Scenario:** JW recycles an unreadable CR3 and restores it from the Recycle Bin. Its tile stays "not found" permanently.
- **Fix (recommendation):** Store NULL when clearing (or filter `""` in `decode_error()`), set `edited_at` explicitly, and move the write to `spawn_blocking`.
- **Verifier:** Confirmed for the cleared-row case. The "newer rawler" case is by design. The edited_at part duplicates CAT-18.

**CAT-26 · The prefix_upper None arm is dead and the comments describing it are wrong: an empty dir returns nothing, not 'every photo'** — correctness · CONFIRMED · found by S10
- **Where:** `crates/catalog/src/lib.rs:1421` (also 1458, 1492, 1745, 1809, 1835, 3065-3077, 3111-3115)
- **What:** `dir_prefix` always ends in `/`, so `prefix_upper` always returns Some, and the "Empty prefix → every photo" arms never run. For `dir == ""` the range is `['/', '0')`, which excludes every `e:/...` path, so these functions return empty. Only `analysis_under` special-cases `""`.
- **Scenario:** A caller that passes `""` expecting whole-catalog results, as the comments document, silently gets an empty map. No current caller does this.
- **Fix (recommendation):** Handle `""` explicitly, as analysis_under does, and delete the dead arms (or make prefix_upper return None for an empty dir).
- **Verifier:** Confirmed. The test at :3112 asserts the `['/','0')` range under a misleading name.

**CAT-27 · restore_exif_capture_times repairs old damage that can no longer happen, on every EXIF pass, inside a write transaction** — perf · CONFIRMED · found by U10
- **Where:** `crates/catalog/src/lib.rs:1796` (1798-1816; also 866-882, 3083); `app/src-tauri/src/library_cmds.rs:1294-1303`
- **What:** `load_image` now keeps the EXIF time, so the damage this function repairs can no longer be created. It still runs after every EXIF pass, and the JSON expression `{real}` appears three times in the UPDATE.
- **Scenario:** About 60 ms of writer-lock time per 4000-photo collection open, on every open, with 0 rows changed after the first run (estimated).
- **Fix (recommendation):** Make it a one-shot v15 migration and delete the per-pass call, or gate it on a per-collection meta flag.
- **Verifier:** Confirmed. The cost is small and on a background pass.

**CAT-28 · The 'Load pass' named throughout the catalog no longer exists: LoadedImage/load_images is the scan's mtime fallback** — naming-drift · CONFIRMED · found by R05
- **Where:** `crates/catalog/src/lib.rs:184` (also 89, 188, 859, 1655, 1673); `crates/library/src/lib.rs:519, 528`; `app/src-tauri/src/library_cmds.rs:371-378`; `docs/app.md:225-230`
- **What:** Comments and types say a "Load pass" fills `captured_at`. The only caller is persist_and_read, which writes the scan's mtime as a fallback. The real capture time comes from the EXIF pass. app.md and the code also use different names for the passes ("metadata pass" vs "EXIF pass", "image-analysis pass" vs "image-stats").
- **Scenario:** lib.rs:184 says captured_at is "None until the Load pass has run", but no such pass runs.
- **Fix (recommendation):** Rename `LoadedImage`/`load_images` (for example to `ScanTime`/`record_scan_times`), and use one name per pass ("EXIF pass", "image-stats pass") in app.md and the code.
- **Verifier:** Confirmed at every cited line.

**CAT-29 · reset_collection_structure's merge/split filter uses '<dir>/' but grouping keys are '<dir>|<file>', so it never matches the collection's own keys** — correctness · CONFIRMED · found by S10
- **Where:** `crates/catalog/src/lib.rs:2266` (also 2273-2276); `crates/library/src/lib.rs:760-761`; `app/src-tauri/src/library_cmds.rs:197-198`
- **What:** The prefix ends in `/`, but grouping keys are `dir|anchor`, so the filter matches only subfolder keys. Only rows migrated from the JSON ledger carry grouping-scope merges and splits, so "Reset to drafts" leaves those rows in place. apply_stored has the same mismatch, so legacy splits are never applied.
- **Scenario:** In a migrated catalog with a legacy grouping merge in collection X, "Reset to drafts" keeps the merge, and apply_stored re-merges those groupings.
- **Fix (recommendation):** Match on `<canon dir>|`, or delete legacy grouping-scope merges and splits in a migration.
- **Verifier:** Confirmed. The grouping scope is written only by migrate.rs, so this affects legacy rows only.

**CAT-30 · Two catalog queries scan the whole photos table: the sidecar drain's dirty list (every drain and every 30 s) and Home's undecodable list** — perf · CONFIRMED · found by P04
- **Where:** `crates/catalog/src/lib.rs:2509` (2509-2522), `:1374-1382`; `app/src-tauri/src/main.rs:1611-1638`; `ui/library.js:3461`
- **What:** `sidecar_dirty` (`WHERE xmp_dirty != 0`) and `decode_errors_all` have no index, so each call scans every photo row along with its blobs. sidecar_dirty runs on every drain and on the 30 s backstop.
- **Scenario:** Idle app, 40k rows. Measured by the finder (synthetic): 23-25 ms per sidecar_dirty against 0.007 ms with a partial index, and about 27 ms per Home render for decode_errors_all.
- **Fix (recommendation):** Add partial indexes on `xmp_dirty != 0` (photos and develop_edits) and on non-empty `decode_error` in a v15 migration.
- **Verifier:** No such indexes exist. The queries run on background threads. Timings not reproduced.

**CAT-31 · delete_emptied_piles builds every pile-member entry in the catalog on each pile edit; piles has no index on collection_id** — perf · CONFIRMED · found by P04
- **Where:** `crates/catalog/src/lib.rs:3056` (3056-3061; callers 578, 594, 850, 2210; also 1545, 2072)
- **What:** The uncorrelated `NOT IN (SELECT parent_id FROM entries WHERE parent_kind='pile')` builds the catalog-wide list on every call, and filters on `piles.collection_id` scan the whole table.
- **Scenario:** Measured by the finder (synthetic, 6.6k piles / 46k entries): 5.7 ms per pile edit against 0.19 ms with a correlated NOT EXISTS. The cost grows with the whole catalog, under the writer lock.
- **Fix (recommendation):** Rewrite as a correlated `NOT EXISTS` and add `CREATE INDEX piles_collection ON piles(collection_id)`.
- **Verifier:** Confirmed. The numbers are synthetic and not reproduced.

**CAT-32 · A ledger rename failure after commit makes the whole catalog open fail and loses the migration summary** — error-handling · CONFIRMED · found by U11
- **Where:** `crates/catalog/src/migrate.rs:210`; `crates/catalog/src/lib.rs:1109`, `:1122-1125`
- **What:** After the migration commits, a failed rename of `ingest-ledger.json` returns Err. open_at propagates it before writing `migrated_summary`, even though it already has a fallback rename that ignores failures.
- **Scenario:** OneDrive or AV locks the ledger. The app shows the fatal startup dialog and quits. The next launch works, but the #105 summary is never written.
- **Fix (recommendation):** Log the rename failure and continue, and write `migrated_summary` inside the migration transaction.
- **Verifier:** Confirmed: `?` after `tx.commit`, and the summary is skipped.

**CAT-33 · A corrupt ledger is recorded only in meta.migrate_error, which nothing reads; the user sees an empty library** — error-handling · CONFIRMED · found by U11
- **Where:** `crates/catalog/src/migrate.rs:40`, `:203`; `app/src-tauri/src/main.rs:1542-1551`
- **What:** A ledger parse failure writes `meta.migrate_error`, which nothing reads, and the catalog starts empty. The breadcrumb write at :203 also swallows its error. Because `migrated_from` stays unset, the parse fails again silently on every launch.
- **Scenario:** A legacy user with a truncated ledger loses all collections, names, piles and flags, and the log says only "catalog open".
- **Fix (recommendation):** Return the failure as a recovery note through open_at so it reaches applog and the UI, and log a failed breadcrumb write.
- **Verifier:** Confirmed: grep finds no reader of `migrate_error`.

**CAT-34 · No tests for the ladder's safety claims: the pre-vN backup, a failed step leaving the previous version, or relink collisions** — test-gap · CONFIRMED · found by S10
- **Where:** `crates/catalog/src/schema.rs:46` (claims at 13-18); `crates/catalog/tests/schema_ladder.rs:229-255`
- **What:** No test injects a failure into a step and checks that the version stays at k-1 with data intact. None checks that `catalog.slcat.pre-vN` exists and opens. Relink is tested only against an unused target.
- **Scenario:** A refactor that moves the version stamp outside the per-step transaction, or skips the backup, would pass the whole suite.
- **Fix (recommendation):** Add a failure-injection test on a cloned v13 catalog, a test that the pre-vN backup exists and opens, and a relink-collision test.
- **Verifier:** Confirmed: "pre-v" appears only in schema.rs:49, and no test injects a failure.

**CAT-35 · The pre-migration backup can be stale or truncated and is then never retaken** — data-safety · CONFIRMED · found by U11
- **Where:** `crates/catalog/src/schema.rs:53` (48-56)
- **What:** The safety copy ignores both errors and the busy result of `wal_checkpoint(TRUNCATE)`. It then runs `std::fs::copy` straight to the final name, and skips the copy whenever that name already exists.
- **Scenario:** A crash during the copy leaves a partial `.pre-v14`. Every later open sees that the file exists and never retakes it. A concurrent reader during the migration (rarer) would leave the copy missing whatever is still in the WAL.
- **Fix (recommendation):** Take the copy with `VACUUM INTO` a temp file (or the backup API), then rename it onto `.pre-vN`.
- **Verifier:** Confirmed at :50, :53 and :54. Case (b) holds; case (a) is rarer.
- **Tracked:** Partly covered by TODO #88, which plans to absorb the `.pre-v<N>` copy.

**CAT-36 · The 'every table has created_at/updated_at in seconds' invariant is broken by history, last_change and recents, and the test list misses two tables** — docs-drift · CONFIRMED · found by S10
- **Where:** `crates/catalog/src/schema.rs:629` (620-636, 284); `crates/catalog/src/lib.rs:54-56, 2352`; `crates/catalog/src/migrate.rs:177`; `docs/architecture/data.md:102-108`; `crates/catalog/tests/timestamps.rs:29-46, 87`
- **What:** lib.rs and data.md promise both stamps, in seconds, on every table "with no exceptions". `history` has a REAL `created_at` and no `updated_at` (and is UPDATEd). `last_change` has no stamps. Older recents rows hold milliseconds (see CAT-22). The `ALL_TABLES` list claims a new table without stamps would fail the test, but history and last_change were added and simply left out.
- **Scenario:** The stamps test is green while two tables have no stamps. Old recents rows read as dated around the year 57000.
- **Fix (recommendation):** Add the stamps or document the exceptions. Build `ALL_TABLES` from `sqlite_master` minus an explicit exemption list. Convert the recents values (CAT-22).
- **Verifier:** Confirmed for history, last_change and the ALL_TABLES omissions, against the docs' "no exceptions".
- Also covers CAT-38.

**CAT-37 · list_collections 'dates = EXIF capture range' includes the scan's file-mtime guesses; the test fixture picks a guess that falls inside the range** — correctness · CONFIRMED · found by U35
- **Where:** `crates/catalog/tests/collection_summary.rs:1855` (fixture at :33); `crates/catalog/src/lib.rs:1848-1859, 2837`; `app/src-tauri/src/mcp.rs:404-406`
- **What:** `photo_summary_in` takes MIN/MAX of `captured_at` over all direct photos, including mtime guesses for photos the EXIF pass has not reached (usually the copy date). The field and the MCP text both say "EXIF capture range". The fixture's guess (200) falls inside 100..300, so the test cannot tell the difference.
- **Scenario:** A June shoot copied in September reports June to September until indexing finishes, and permanently for files whose EXIF has no capture time.
- **Fix (recommendation):** Aggregate only over rows with real EXIF, or relabel the field. Put the fixture's guess outside the range and assert the intended behaviour.
- **Verifier:** Confirmed at lib.rs:1855, set_exif keeping the guess, and the fixture.

**CAT-39 · Lowercased catalog keys are used as file paths, so case-sensitive NTFS folders fail silently and case-only twins collapse into one row** — correctness · CONFIRMED · found by P-C2
- **Where:** `app/src-tauri/src/main.rs:188` (187-190); `crates/catalog/src/lib.rs:2509-2522`; `crates/catalog/src/xmp.rs:49-51`; `crates/ingest/src/pathkey.rs:38-46`
- **What:** The drain opens lowercased keys as real paths. In a case-sensitive NTFS directory (for example one created from WSL), the lowercased path does not exist, so the row is skipped silently forever. Files that differ only in case share one row, and sidecars are written under a lowercased name.
- **Scenario:** A shoot copied with rsync from WSL: the user flags 50 frames, no XMP is ever written, and nothing is logged.
- **Fix (recommendation):** Open files by a case-preserved path (from the collection path plus the stored filename). At minimum, log a missing file once.
- **Verifier:** Confirmed. The configuration is rare, hence LOW.

**CAT-40 · Capture times go naive EXIF -> epoch -> naive in the machine's current zone; OffsetTimeOriginal is read but ignored** — correctness · CONFIRMED · found by P-C3
- **Where:** `crates/ingest/src/capture.rs:604` (604-612, 106-121); `app/src-tauri/src/library_cmds.rs:153-158, 391-396`; `crates/ingest/src/lib.rs:254`
- **What:** EXIF wall time is converted to an epoch in the machine's zone at the time of the EXIF pass, and converted back in whatever zone the machine is in at display. A time inside the local spring-forward gap returns None and is dropped. OffsetTimeOriginal is used only for diagnostics. mtime-based values are true instants, so they are not comparable with these across a zone change.
- **Scenario:** If the laptop's zone changes after the EXIF pass, earlier frames display shifted by the zone difference while later ones are correct, which mis-sorts the library. A frame shot abroad at a time that falls in the local DST gap gets no date.
- **Fix (recommendation):** Store the camera wall time as naive, or as an epoch computed with OffsetTimeOriginal when present, and display it without converting through the current zone.
- **Verifier:** The mechanism was traced as described. The finder notes it was not reproduced end to end.

**CAT-41 · settings() turns any DB or JSON error into Settings::default() silently** — error-handling · PLAUSIBLE · found by U09
- **Where:** `crates/catalog/src/lib.rs:1196` (1196-1203); `crates/ingest/src/lib.rs:1116-1137`; `app/src-tauri/src/ingest_cmds.rs:54, 186, 249`
- **What:** Read and parse failures both become defaults with no log. `ing::Settings` has no struct-level `#[serde(default)]`, so a field added later without a default would likely make every stored blob fail to parse.
- **Scenario:** If such a field is added, the Settings UI would show blanks and saving would overwrite the real blob. (The finder's claim that an import would copy into the working directory is refuted: ingest_cmds.rs:249 refuses an empty library_root.)
- **Fix (recommendation):** Add `#[serde(default)]` on Settings, and log (or return Result) on read and parse failure.
- **Verifier:** The silent default is confirmed. The harm depends on a future field without a default, so it is hypothetical.

**CAT-42** is listed under "Already tracked, still true".

**CAT-43 · read_version silently turns an unparseable schema_version into 0, re-runs the ladder, and v14 then fails** — correctness · PLAUSIBLE · found by U11
- **Where:** `crates/catalog/src/schema.rs:90`; `:738-743`
- **What:** A garbled `schema_version` (for example `" 14"`, from a hand edit) parses to 0, so the ladder re-runs from v1 on a v14 catalog and skips the pre-vN backup (which needs `have > 0`). The title's "v14 then fails" does not hold: v1 recreates an empty `pile_members` and v14 proceeds. The likely risk is that historical data rewrites (v3, v6, v14's pile cleanup) are re-applied to a healthy catalog instead of the app refusing to open it.
- **Scenario:** If `schema_version` is hand-edited to `"14\n"`, the next open re-runs every migration with no backup. Most steps look idempotent, so actual damage was not established.
- **Fix (recommendation):** Fail with a clear error when the value is present but not an integer, and reserve 0 for "row absent".
- **Verifier:** The code path is confirmed, and the steps look mostly idempotent (has_column guards, the >1e11 guard). Reaching it needs a hand edit.

**CAT-44 · edited_at sub-second test depends on wall-clock advancing between two autocommit UPDATEs (hypothesis: intermittently fails)** — test-gap · PLAUSIBLE · found by U35
- **Where:** `crates/catalog/tests/timestamps.rs:221` (212-221); `crates/catalog/src/schema.rs:836-837`
- **What:** The test asserts `second > first` for two back-to-back stamps from `unixepoch('subsec')`. It likely passes only because each WAL commit's fsync takes long enough for the clock to tick. On a fast disk or with a coarse timer, the two stamps could be equal.
- **Scenario:** If both UPDATEs land in the same clock tick, the test fails with no code change, which would make parallel worktree runs flaky.
- **Fix (recommendation):** Backdate `edited_at` to a fixed fractional value before the second UPDATE, or assert that the stamp has a fractional part.
- **Verifier:** No strictly increasing guarantee exists. The failure was not established without running the test.

**CAT-45 · pathkey::parent returns non-canonical 'e:' for a file at a drive root** — correctness · PLAUSIBLE · found by U21
- **Where:** `crates/ingest/src/pathkey.rs:161` (161-165); `app/src-tauri/src/mcp.rs:173, 356, 742, 801`; `crates/catalog/src/lib.rs:1324`
- **What:** `parent("e:/a.cr3")` returns `"e:"`, but canon and stored drive-root collection paths use `"e:/"`. collection_for_photo works around this. The MCP callers use the result directly, where `Path::new("e:").join(..)` gives a drive-relative path.
- **Scenario:** An MCP tool working on a pile in a drive-root collection likely looks up `"e:"`. It usually still works, because the drive-relative path resolves against the per-drive cwd, which is normally the root. No end-to-end failure was shown.
- **Fix (recommendation):** Return `Some("e:/")` to match canon, and add a test case.
- **Verifier:** The non-canonical return value is confirmed, and flags_under is safe because it re-canonicalises. No end-to-end failure was shown.

### NIT

**CAT-46 · Small style issues: a path canonicalised twice, and the ImportRecord row mapper duplicated** — style · CONFIRMED · found by U10
- **Where:** `crates/catalog/src/lib.rs:2448` (also 2473, 2539, 2580, 1889-1901, 1916-1925, 2796-2797)
- **What:** Four accessors shadow `path` with `canon(path)` and then call canon again. `imports()` and `import_get()` carry identical ImportRecord closures that silently swallow a corrupt `copies` value. `depth > 4` in register_media_dirs has no stated reason.
- **Scenario:** The next ImportRecord field has to be added in two places, or one reader drops it.
- **Fix (recommendation):** Drop the second canon call. Extract `import_record_from_row` and log a corrupt `copies`. Name the depth limit as a const with its reason.
- **Verifier:** All confirmed. Harmless but redundant.

**CAT-47 · CatalogTx::set_flag takes actor/seq and discards them; appdata_dir duplicates ledger_path with a '.' fallback** — refactor · CONFIRMED · found by U09
- **Where:** `crates/catalog/src/lib.rs:379` (also 373-377, 45-48); `crates/ingest/src/lib.rs:1157-1160`
- **What:** `let _ = (actor, seq);` discards both parameters, and attribution now lives in history. appdata_dir and ledger_path each re-derive `%APPDATA%\Storylight`, and both fall back to `.`.
- **Scenario:** Every flag caller mints a SeqId for nothing. With APPDATA unset, the catalog is created in the working directory.
- **Fix (recommendation):** Drop the parameters or record them. Share one helper in `ingest` (catalog depends on ingest), and fail loudly when APPDATA is missing.
- **Verifier:** Confirmed at both sites.

**CAT-49 · Stream-of-consciousness comment and names that over- or under-state what the piles and ladder tests check** — style · CONFIRMED · found by U35
- **Where:** `crates/catalog/tests/piles.rs:136` (also :76); `crates/catalog/tests/schema_ladder.rs:107`; `crates/catalog/tests/migration.rs:316`; `crates/catalog/src/lib.rs:1069`
- **What:** piles.rs:136-137 contains a thinking-aloud aside ("wait, we pull c,d"). The "incrementally" test calls load_images once. `v3_converts_...` also asserts the later steps. The comment at migration.rs:316 and the message at lib.rs:1069 say integrity_check, but the code runs quick_check.
- **Scenario:** A reader looking for incremental-load coverage or the quick_check behaviour is misled.
- **Fix (recommendation):** Rewrite the piles comment, rename the tests, and say quick_check in the comment and the message.
- **Verifier:** All confirmed. "Incrementally" is arguable because the row is pre-flagged.

**CAT-50 · Comments in tests narrate history (old bugs, 'used to', dated incidents)** — comment-rule · CONFIRMED · found by U35
- **Where:** `crates/catalog/tests/schema_ladder.rs:3` (also 70, 225-227); `crates/catalog/tests/prune_collections.rs:94-96`; `crates/catalog/tests/timestamps.rs:143-144, 202`
- **What:** The test comments describe past bugs and states instead of the property under test.
- **Scenario:** These break the project rule that history belongs in commit messages.
- **Fix (recommendation):** Restate each as the property under test, for example "reopening never rewrites the version".
- **Verifier:** All quoted lines exist as stated.

**CAT-51 · Self-contradicting comment in the legacy backfill test: 'existing updated_at is never overwritten, including the millisecond one', then asserts it is converted** — style · CONFIRMED · found by U35
- **Where:** `crates/catalog/tests/timestamps.rs:268` (273-278)
- **What:** The comment says the millisecond `updated_at` is never overwritten, and the assertion expects v6 to convert it to seconds.
- **Scenario:** The comment at :268-269 says "never overwritten", while :278 expects 1767268800123 to become 1767268800.
- **Fix (recommendation):** Reword: photos.updated_at keeps its value, and develop_edits.updated_at, the only millisecond column, is converted to seconds.
- **Verifier:** Confirmed contradiction.

### Already tracked, still true

- **CAT-42 · The ledger migration's set_members can leave empty kept piles and overcounts its stats**: tracked as CODE-REVIEW-FINDINGS #31 / TODO #104 (migrate.rs drift). PLAUSIBLE. The verifier corrected the scenario: the empty pile is an orphan row with no entry, removed by the next `delete_emptied_piles`, and whether it ever shows was not established. The stats inflation (INSERT OR IGNORE counted as +1) is confirmed.
- **CAT-48 · migrate.rs re-implements writer() and looks up collections with lower()=lower(), bypassing the NOCASE index**: tracked as CODE-REVIEW-FINDINGS #31 / TODO #104 (migrate.rs drift). CONFIRMED.
- Partly tracked, so kept in the sections above: CAT-1 (TODO #166(d)), CAT-4 (TODO #166(d)), CAT-11 (related to #31/#104), CAT-13 (related to TODO #87), CAT-15 (near #29/#31), CAT-35 (TODO #88).
