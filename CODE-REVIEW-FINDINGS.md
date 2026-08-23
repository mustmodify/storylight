# Code review — foundation implementation (676a62b..HEAD)

> **STATUS, 2026-08-09.** The 19 fixed findings — all ten of Tier 1, plus
> #11–#18, #20 and #30 — have been **removed** from this file rather than
> ticked off. What remains below is what is still true. The fixes and their
> reasoning live in the commit messages, which is where a changelog belongs;
> leaving them here got them re-read and re-investigated by later sessions.
>
> Original numbering is kept so the commit messages still resolve. Gaps are
> fixed items, not lost ones.
>
> **UPDATE, 2026-08-16.** Second removal batch — the catalog-performance work
> of 2026-08-16 closed **#22** (import_get → keyed SELECT), **#23**
> (flags_under → sargable index range), **#24** (quick_check instead of full
> integrity_check), **#25** (library_set_flag batched in one transaction —
> this was the same work as the now-done TODO #44), and **#28** (thumbnail
> cache key computed once). Removed here for the same reason as the first
> batch. Still-open perf items are #21, #26, #27.
>
> **UPDATE, 2026-08-23.** Third removal batch: **#19** (`thumb://` URLs now
> carry `&v=<mtime>` via `thumbVersions` in `ui/main.js` — TODO #99), **#26**
> (the sidecar drain is woken by the message bus, not a 2 s poll — TODO #98),
> **#32** (`xmp.rs` writes through `storylight_ingest::write_atomic`) and
> **#37** (dead code gone; `MigrationStats` now stored as
> `meta.migrated_summary` — TODO #105). **#29** is trimmed to its residue and
> **#39** moved to "Noted, not bugs". Still-open perf items are #21 and #27.
> Line numbers below were re-verified on this date.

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
   `crates/catalog/src/xmp.rs:~50` — `with_extension("xmp")` collides
   `IMG_0001.CR3` and `IMG_0001.JPG` onto one `IMG_0001.xmp`; last writer wins
   and seeding applies one file's flag/edit to both (a picked raw can become a
   reject after a rebuild). Fix: LR convention is stem-based, so this needs a
   deliberate policy — at minimum detect the pair case and prefer the raw,
   or use `IMG_0001.JPG.xmp`-style names for non-raw media (LR ignores
   sidecars for JPEGs anyway).

## Tier 2 — correctness / consistency

19. *(Residue only — the main finding is fixed.)* **Welcome tiles' thumb://
    URLs are still unversioned.** `app/src-tauri/src/main.rs:~1021` serves
    `max-age=604800, immutable`; the grid/drawer URLs now carry `&v=<mtime>`
    (`thumbVersions`, `ui/main.js:38-64`), but Welcome tiles pass bare paths
    with no frame `epoch`, so a changed file there can show a stale thumb until
    the cache expires.

## Tier 3 — performance (measured against this app's own budgets)

21. **[×3] Sidecar seeding parses every .xmp before the freshness check, on
    every scan and every structural edit.** `crates/catalog/src/lib.rs:~2046`
    (`read_sidecar` inside `seed_dir_from_sidecars`, ~2021) via
    `library_cmds.rs:~229` (`seed_sidecars`) — a fully-culled 1300-frame collection re-reads
    and XML-parses 1300 sidecars per open/merge/split/rename, partly on the
    async runtime (blocking thumb:// responses). Fix: batch-fetch updated_at,
    compare sidecar mtime BEFORE parsing, run in spawn_blocking, and/or a
    per-dir high-water mtime. (The per-directory writes are now one
    transaction — TODO #86 — but every sidecar is still parsed first.)
27. **piles_query is N+1** — single JOIN (`crates/catalog/src/lib.rs:~1603`).

## Tier 4 — structure / duplication (fix opportunistically)

29. Display-name fallback: the helper exists (`pathkey::display_name`, used by
    `ingest_cmds.rs` and `library_cmds.rs:~143`), but the pattern is still
    hand-rolled at `crates/catalog/src/migrate.rs:~61` and
    `library_cmds.rs:~1054` / `~1348`.
31. `migrate.rs` re-implements accessors as raw SQL; already drifted
    (INSERT OR IGNORE vs UPSERT; missing recents cap). Share
    `fn *_tx(&Transaction)` forms.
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
38. `ingest_import` bypasses the `seed_sidecars` logging wrapper
    (`ingest_cmds.rs:~277` calls `seed_dir_from_sidecars` directly). TODO #160.
40. Preload-before-swap image loader hand-rolled twice with different
    cache-hit semantics (`library.js:1341` vs `:1418`) — shared helper.

## Noted, not bugs

- (#39) The flag path's inline `if ms > 20.0` before `applog::perf`
  (now `app/src-tauri/src/mutations/flag.rs`, the `flag/set` receiver) is deliberate, not a re-implementation: `perf`
  logs an INFO line on every call under budget, and culling fires this per
  keystroke, so the gate keeps the log quiet unless the budget is blown.

- Float-raw `*f as u16` truncation (black float DNGs) is pre-existing behavior
  the plan explicitly said to preserve; file as a future fix with the
  full-quality demosaic work.
- The `xmpDM:pick` LR ≥13.2 interop claim in xmp.rs comments/docs is from
  verified web research but has **not** been confirmed against a real LR
  install — the standing "run the real LR interop test" loose end covers it.
