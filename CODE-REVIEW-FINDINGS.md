# Code review — foundation implementation (676a62b..HEAD)

> **STATUS, 2026-08-09.** The 19 fixed findings — all ten of Tier 1, plus
> #11–#18, #20 and #30 — have been **removed** from this file rather than
> ticked off. What remains below is what is still true. The fixes and their
> reasoning live in the commit messages, which is where a changelog belongs;
> leaving them here got them re-read and re-investigated by later sessions.
>
> Original numbering is kept so the commit messages still resolve. Gaps are
> fixed items, not lost ones.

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

4. **RAW+JPEG pairs share one sidecar and cross-contaminate.**
   `crates/catalog/src/xmp.rs:46` — `with_extension("xmp")` collides
   `IMG_0001.CR3` and `IMG_0001.JPG` onto one `IMG_0001.xmp`; last writer wins
   and seeding applies one file's flag/edit to both (a picked raw can become a
   reject after a rebuild). Fix: LR convention is stem-based, so this needs a
   deliberate policy — at minimum detect the pair case and prefer the raw,
   or use `IMG_0001.JPG.xmp`-style names for non-raw media (LR ignores
   sidecars for JPEGs anyway).

## Tier 2 — correctness / consistency

19. **thumb:// URLs are immutable-cached but not content-keyed.**
    `app/src-tauri/src/main.rs:338` — `max-age=604800, immutable` on a URL
    keyed only by path+px can pin a stale thumb for a week after a file at
    the same path changes. Accepted-risk by design, but cheap to fix: append
    `&v=<mtime>` to the URL (the disk cache key already uses mtime).

## Tier 3 — performance (measured against this app's own budgets)

21. **[×3] Sidecar seeding parses every .xmp before the freshness check, on
    every scan and every structural edit.** `crates/catalog/src/lib.rs:~812`
    via `library_cmds.rs:86` — a fully-culled 1300-frame collection re-reads
    and XML-parses 1300 sidecars per open/merge/split/rename, partly on the
    async runtime (blocking thumb:// responses). Fix: batch-fetch updated_at,
    compare sidecar mtime BEFORE parsing, run in spawn_blocking, and/or a
    per-dir high-water mtime.
22. **`import_get` loads the whole imports table for one key** (×2 finders)
    — `crates/catalog/src/lib.rs:387`; make it a keyed SELECT like meta_get.
23. **`flags_under` is a non-sargable full-table scan** — index-range scan on
    the existing UNIQUE index instead (`lib.rs:328`).
24. **`PRAGMA integrity_check` on every launch** is O(DB); use quick_check or
    gate on unclean-shutdown (`lib.rs:205`).
25. **`library_set_flag` loops autocommit UPSERTs per photo** — wrap the batch
    in one transaction (`library_cmds.rs:332`).
26. **Sidecar thread polls the DB every 2 s forever** — arm with an AtomicBool
    set by writers (`main.rs:430`).
27. **piles_query is N+1** — single JOIN (`lib.rs:507`).
28. **thumbnail_cached computes the cache key (stat+hash) twice per miss**
    (`crates/ingest/src/lib.rs:371`).

## Tier 4 — structure / duplication (fix opportunistically)

29. Display-name fallback duplicated ×4 (`ingest_cmds.rs:74/256`,
    `library_cmds.rs:657`, `migrate.rs:59`) — one helper.
31. `migrate.rs` re-implements accessors as raw SQL; already drifted
    (INSERT OR IGNORE vs UPSERT; missing recents cap). Share
    `fn *_tx(&Transaction)` forms.
32. Atomic write-then-rename hand-rolled twice with different semantics
    (`xmp.rs:293`, `ingest lib.rs:376`) — one `write_atomic()` (also fixes #5).
33. Media-extension predicate now has five copies — use
    `storylight_library::is_media_path` or move next to RAW/IMG_EXTS.
34. `resetDevelop()` ≡ `applyDevelop(null)` (`develop.js:196`); the 5-step
    photo-switch sequence is pasted ×3 (`library.js:1200/1250`, `main.js:679`).
35. DevelopEdit field list exists in 3 unlinked copies (struct, xmp.rs string
    keys, develop.js sliders) — a renamed slider silently stops exporting to
    LR. Move the struct to the catalog crate and derive the crs mapping.
36. XMP write-behind (drain/debounce/flush) lives in the shell; slcli writing
    flags would dirty rows that never drain. Move a `SidecarWriter` into the
    catalog crate.
37. Dead code: `push_recent` (ingest), `collection_id_for_path` (catalog),
    write-only `MigrationStats`, unused `photos.mtime/size` columns.
38. `ingest_import` bypasses the `seed_sidecars` logging wrapper
    (`ingest_cmds.rs:269`).
39. `library_set_flag` re-implements applog::perf's budget gate inline
    (`library_cmds.rs:340`).
40. Preload-before-swap image loader hand-rolled twice with different
    cache-hit semantics (`library.js:1341` vs `:1418`) — shared helper.

## Noted, not bugs

- Float-raw `*f as u16` truncation (black float DNGs) is pre-existing behavior
  the plan explicitly said to preserve; file as a future fix with the
  full-quality demosaic work.
- The `xmpDM:pick` LR ≥13.2 interop claim in xmp.rs comments/docs is from
  verified web research but has **not** been confirmed against a real LR
  install — the standing "run the real LR interop test" loose end covers it.
