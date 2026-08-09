# Code review — foundation implementation (676a62b..HEAD)

> **STATUS, 2026-08-09.** 19 of the 40 findings are fixed, including all ten of
> Tier 1. Each is tagged **[FIXED]** or **[OPEN]** below. Do not read an
> untagged claim as current — this file is now a changelog as much as a to-do
> list, which is exactly the confusion it caused before being marked up.
>
> The Tier 1 fixes landed with tests where the bug had a testable shape:
> `crates/catalog/tests/schema_ladder.rs` covers the migration ladder (#12),
> the path/prefix boundary (#8), and relink (#15); `crates/ingest/src/pathkey.rs`
> carries the canonicalisation rules (#7, #30) with its own tests.
>
> **Still open and worth knowing about:** #4 (RAW+JPEG share one sidecar — a
> product decision, tracked in TODO.md), #19 (thumb:// URLs not content-keyed),
> and all of Tier 3 (performance) except what the decode-error cache
> incidentally fixed. Tier 4 is largely untouched apart from #30.


Adversarial multi-agent review of the GPU-demosaic / thumb:// / catalog+XMP
commits, 2026-08-08. Ten reviewers (line-by-line, removed-behavior audit,
cross-file tracer, language pitfalls, wrapper correctness, reuse,
simplification, efficiency, altitude, conventions) over the full diff.
Findings deduplicated; items marked **[×N]** were found independently by N
reviewers. Line numbers were verified against the working tree at review time.

> **⚠ INCIDENT CONTEXT — RESOLVED:** the "emptied catalog" observed while this
> review ran was **not caused by any of these findings**. Root cause was MSIX
> AppData virtualization (agent-launched processes see a redirected
> `%APPDATA%` — see the landmine note at the top of docs/app.md and
> docs/incident-2026-08-08-appdata-and-review.md). The items below that were
> flagged [WIPE-SUSPECT] during the incident are retained as ordinary
> findings — they are real code weaknesses, just not what happened that day.

---

## Tier 1 — data loss / user work destroyed

1. **[FIXED]** **[×3] Mid-scan edits are visually reverted by stale decoration.**
   `app/src-tauri/src/library_cmds.rs:138` — `library_scan_progress` snapshots
   names/merges/splits/piles into one `Decoration` *before* the scan and reuses
   it for every partial tick AND the final result (~:189, :220). The partial UI
   is deliberately fully interactive, so a rename/merge/split/pile made
   mid-scan persists to the catalog but *vanishes from screen* at the next
   partial and again at the final render. The pre-port code reloaded state per
   tick. Fix: re-fetch decoration per partial tick (or at least for the final
   apply); a cheap `decoration_generation` counter bumped by the mutating
   commands would let the ticker skip refetching when nothing changed.

2. **[FIXED]** **[×2] Pre-migration flags are never mirrored to XMP.**
   `crates/catalog/src/migrate.rs:164` — migrated flag rows leave
   `photos.xmp_dirty` at default 0, so `drain_sidecars` never writes sidecars
   for any flag set before the update. The corruption-rebuild path
   ("re-seed from sidecars") therefore recovers **none** of the pre-migration
   culling — the exact scenario the sidecars exist for. Fix: set `xmp_dirty=1`
   on migrated flag inserts (or run a one-time "mark all flagged dirty" after
   migration).

3. **[FIXED]** **[×3] Lightroom color labels are destroyed on first sidecar write, and
   labels never round-trip.** `crates/catalog/src/xmp.rs:64` — the writer
   unconditionally claims `xmp:Label` (None ⇒ remove), the foreign-sidecar
   merge strips it, and `seed_dir_from_sidecars` ignores `read.label`
   (`crates/catalog/src/lib.rs:~840`). An LR-authored label ("Red") is removed
   from the sidecar on the first Storylight flag/edit and was never captured
   into the catalog — unrecoverable. Fix: only emit `xmp:Label` when we have a
   label; never strip a foreign label we didn't set; seed `read.label` into
   `photos.label_slot` (name→slot mapping via the labels table).

4. **[OPEN]** **RAW+JPEG pairs share one sidecar and cross-contaminate.**
   `crates/catalog/src/xmp.rs:46` — `with_extension("xmp")` collides
   `IMG_0001.CR3` and `IMG_0001.JPG` onto one `IMG_0001.xmp`; last writer wins
   and seeding applies one file's flag/edit to both (a picked raw can become a
   reject after a rebuild). Fix: LR convention is stem-based, so this needs a
   deliberate policy — at minimum detect the pair case and prefer the raw,
   or use `IMG_0001.JPG.xmp`-style names for non-raw media (LR ignores
   sidecars for JPEGs anyway).

5. **[FIXED]** **[×2] Exit-flush and the 2 s drain thread race on the same tmp file.**
   `crates/catalog/src/xmp.rs:293` + `app/src-tauri/src/main.rs:495` — both
   drains run concurrently at quit and share the pid-based tmp name
   (`.xmp.tmp.<pid>`), so one thread can rename a file the other is mid-write:
   a torn sidecar gets renamed into place *and marked clean*. Fix: serialize
   drains (a Mutex or an AtomicBool "drain running"), and/or make tmp names
   unique per call (counter/thread id).

6. **[FIXED]** **Flag change during a drain write is lost from XMP.**
   `app/src-tauri/src/main.rs:66` — `sidecar_mark_clean` runs unconditionally
   after the write; a P→X pressed between `sidecar_state` read and mark-clean
   has its dirty bit cleared without ever reaching the sidecar. Fix:
   compare-and-clear (only mark clean if `updated_at` unchanged), or re-check
   dirtiness inside the same transaction as the clear.

7. **[FIXED]** **[×3] Unicode vs ASCII lowercasing splits the flag keyspace.**
   `crates/catalog/src/lib.rs:328-343` uses Rust `to_lowercase()` and SQL
   `lower()` (ASCII-only) while the UI/commands and all migrated ledger keys
   used `to_ascii_lowercase()`. On any non-ASCII path (`…\Übung\…`) migrated
   flags become invisible and re-flagging creates a *second* diverging row.
   Fix: one `canon_path()` helper (single crate, used everywhere) — or store
   verbatim and rely solely on COLLATE NOCASE, never lowercasing in Rust.

8. **[FIXED]** **Prefix matching has no path-separator boundary.**
   `crates/catalog/src/lib.rs:333` (`flags_under`) and
   `app/src-tauri/src/library_cmds.rs:832` (`library_reset_groupings`) —
   `E:\Photos\Concert` also matches `E:\Photos\Concert2`: flags bleed between
   sibling collections, and **Reset on Concert silently wipes Concert2's
   merges/splits**. Fix: append the separator to the prefix before matching.

9. **[FIXED]** **Stale develop edit can be written onto the wrong photo.**
   `ui/library.js:1255` — `applyDevelop(res.edit)` has no generation guard: a
   slow `open_image` for photo A resolving after the user stepped to photo B
   applies A's edit to B's sliders; the next slider touch persists A's values
   under B's path (catalog + sidecar). Fix: capture a token/currentDevelopPath
   before the await and bail if it changed (same pattern as `scanGen`).

10. **[FIXED]** **Corrupt develop JSON is silently discarded, then overwritten.**
    `app/src-tauri/src/main.rs:206` — `.ok().flatten().and_then(...ok())`
    turns an unparseable `develop_edits.params` into "no edit"; the first
    slider move then overwrites the stored blob and the sidecar. This is the
    old load_ledger silent-zeroing pattern in miniature. Fix: log the parse
    failure; keep the blob (write the new edit only after an explicit user
    change, or back up the unparseable value first).

## Tier 2 — correctness / consistency

11. **[FIXED]** **[WIPE-SUSPECT] Migration/again-run and abort paths.**
    `crates/catalog/src/migrate.rs:206` — the post-commit ledger rename
    propagates errors, so a transiently-locked `ingest-ledger.json` fails
    `open_default` *after* a successful migration → app aborts on first run.
    Related: the delete-partial-DB-and-retry logic keys off `meta.migrated_from`;
    if that stamp is ever missing (or clobbered — see #12) while the ledger is
    already `.migrated`, a re-migration produces a **valid empty catalog**,
    which matches the observed wipe. Verify exactly when open_at deletes and
    recreates, and make the "partial DB" test conservative (e.g. require BOTH
    missing stamp AND missing schema).

12. **[FIXED]** **[WIPE-SUSPECT] Schema versioning is decorative and self-clobbering.**
    `crates/catalog/src/lib.rs:199` — `meta.schema_version` is unconditionally
    stamped "1" at the end of every open (a v2 catalog opened by v1 code is
    silently downgraded-in-place), and upgrades are ad-hoc `pragma_table_info`
    probes. Fix: read version once at open; numbered migration ladder; refuse
    to open a newer version; stamp only after success.

13. **[FIXED]** **[WIPE-SUSPECT] Multi-statement command sequences aren't transactional.**
    `app/src-tauri/src/library_cmds.rs:834` (reset = set_merges + set_splits +
    piles_delete_for as three independent commits), `ingest_relink`
    (`ingest_cmds.rs:151-168`: import_put commits, then collection_relink can
    fail on UNIQUE) — an error or kill mid-sequence leaves half-applied state
    the old single-file save could never produce. Fix: one transaction per
    user gesture.

14. **[FIXED]** **CPU demosaic has R/B swapped for GRBG/GBRG.**
    `crates/pipeline/src/lib.rs:688` — `demosaic_half`'s string match
    contradicts `cfa_quad_offsets` (and the new test table): GRBG/GBRG render
    red/blue swapped on the CPU path (slcli). Invisible on JW's RGGB Canon;
    real for other cameras. Fix demosaic_half to derive offsets via
    `cfa.color_at` like the GPU path.

15. **[FIXED]** **Relink orphans flags and develop edits.**
    `app/src-tauri/src/ingest_cmds.rs:151` — relinking a moved collection
    updates imports+collections but leaves `photos.path`/`develop_edits.path`
    keyed to the old folder: every flag and edit "disappears". Fix: relink
    must also rewrite the path prefixes of both tables (one transaction with
    #13).

16. **[FIXED]** **Trailing set_params after a mid-drag photo switch.**
    `ui/develop.js:230` — the `devPending` re-fire can dispatch the *reset*
    state after `open_image` applied B's stored edit: viewport shows defaults
    while sliders show the edit. Fix: cancel `devPending` in the photo-switch
    flush.

17. **[FIXED]** **No exit flush for the 400 ms develop-save debounce.**
    `ui/develop.js:152` — edit + quick close loses the last adjustment
    (rendered but never saved). Fix: flush on `beforeunload`/window close.

18. **[FIXED]** **404'd thumbs can't recover.** `ui/main.js:33` — the error handler
    removes `src`, so a thumb that 404'd while a card was unplugged never
    retries even though the backend deliberately omits Cache-Control on 404.
    Fix: keep the src (or mark and retry on a later render), don't strip it.

19. **[OPEN]** **thumb:// URLs are immutable-cached but not content-keyed.**
    `app/src-tauri/src/main.rs:338` — `max-age=604800, immutable` on a URL
    keyed only by path+px can pin a stale thumb for a week after a file at
    the same path changes. Accepted-risk by design, but cheap to fix: append
    `&v=<mtime>` to the URL (the disk cache key already uses mtime).

20. **[FIXED]** **Filename header shows the whole path.** `ui/library.js:1207` — split
    regex `/[\/]/` lacks the backslash class (`/[\\/]/` in main.js is right).

## Tier 3 — performance (measured against this app's own budgets)

21. **[OPEN]** **[×3] Sidecar seeding parses every .xmp before the freshness check, on
    every scan and every structural edit.** `crates/catalog/src/lib.rs:~812`
    via `library_cmds.rs:86` — a fully-culled 1300-frame collection re-reads
    and XML-parses 1300 sidecars per open/merge/split/rename, partly on the
    async runtime (blocking thumb:// responses). Fix: batch-fetch updated_at,
    compare sidecar mtime BEFORE parsing, run in spawn_blocking, and/or a
    per-dir high-water mtime.
22. **[OPEN]** **`import_get` loads the whole imports table for one key** (×2 finders)
    — `crates/catalog/src/lib.rs:387`; make it a keyed SELECT like meta_get.
23. **[OPEN]** **`flags_under` is a non-sargable full-table scan** — index-range scan on
    the existing UNIQUE index instead (`lib.rs:328`).
24. **[OPEN]** **`PRAGMA integrity_check` on every launch** is O(DB); use quick_check or
    gate on unclean-shutdown (`lib.rs:205`).
25. **[OPEN]** **`library_set_flag` loops autocommit UPSERTs per photo** — wrap the batch
    in one transaction (`library_cmds.rs:332`).
26. **[OPEN]** **Sidecar thread polls the DB every 2 s forever** — arm with an AtomicBool
    set by writers (`main.rs:430`).
27. **[OPEN]** **piles_query is N+1** — single JOIN (`lib.rs:507`).
28. **[OPEN]** **thumbnail_cached computes the cache key (stat+hash) twice per miss**
    (`crates/ingest/src/lib.rs:371`).

## Tier 4 — structure / duplication (fix opportunistically)

29. **[OPEN]** Display-name fallback duplicated ×4 (`ingest_cmds.rs:74/256`,
    `library_cmds.rs:657`, `migrate.rs:59`) — one helper.
30. **[FIXED]** Path canonicalization decided per-accessor — one `canon_path()` (see #7).
31. **[OPEN]** `migrate.rs` re-implements accessors as raw SQL; already drifted
    (INSERT OR IGNORE vs UPSERT; missing recents cap). Share
    `fn *_tx(&Transaction)` forms.
32. **[OPEN]** Atomic write-then-rename hand-rolled twice with different semantics
    (`xmp.rs:293`, `ingest lib.rs:376`) — one `write_atomic()` (also fixes #5).
33. **[OPEN]** Media-extension predicate now has five copies — use
    `storylight_library::is_media_path` or move next to RAW/IMG_EXTS.
34. **[OPEN]** `resetDevelop()` ≡ `applyDevelop(null)` (`develop.js:196`); the 5-step
    photo-switch sequence is pasted ×3 (`library.js:1200/1250`, `main.js:679`).
35. **[OPEN]** DevelopEdit field list exists in 3 unlinked copies (struct, xmp.rs string
    keys, develop.js sliders) — a renamed slider silently stops exporting to
    LR. Move the struct to the catalog crate and derive the crs mapping.
36. **[OPEN]** XMP write-behind (drain/debounce/flush) lives in the shell; slcli writing
    flags would dirty rows that never drain. Move a `SidecarWriter` into the
    catalog crate.
37. **[OPEN]** Dead code: `push_recent` (ingest), `collection_id_for_path` (catalog),
    write-only `MigrationStats`, unused `photos.mtime/size` columns.
38. **[OPEN]** `ingest_import` bypasses the `seed_sidecars` logging wrapper
    (`ingest_cmds.rs:269`).
39. **[OPEN]** `library_set_flag` re-implements applog::perf's budget gate inline
    (`library_cmds.rs:340`).
40. **[OPEN]** Preload-before-swap image loader hand-rolled twice with different
    cache-hit semantics (`library.js:1341` vs `:1418`) — shared helper.

## Noted, not bugs

- Float-raw `*f as u16` truncation (black float DNGs) is pre-existing behavior
  the plan explicitly said to preserve; file as a future fix with the
  full-quality demosaic work.
- The `xmpDM:pick` LR ≥13.2 interop claim in xmp.rs comments/docs is from
  verified web research but has **not** been confirmed against a real LR
  install — the standing "run the real LR interop test" loose end covers it.
