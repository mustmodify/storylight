# Code review — foundation implementation (676a62b..HEAD)

> **STATUS, 2026-10-18.** Open: #19 (Welcome tiles' thumbnail URLs), #21 (sidecar seeding parses before the freshness check), #31 (migrate.rs
> accessors), #33 (the media predicate's remaining copies), #35 (the DevelopEdit field list; pinned by tests). Every other finding of the review
> was fixed and removed; the fixes and their reasons are in the commit messages, and the original numbering is kept so those messages still
> resolve (gaps are fixed items, not lost ones). `TODO #N` below means todo N in the dev store (`todo_list {id: N}`) or, for the early ones,
> docs/old/TODO-2026-08-29.md. On 2026-10-18 #29, #36 and #38 were found fixed and removed; #19, #21 and #31 were not re-measured.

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

None open. (#4, RAW+JPEG sharing one sidecar, closed 2026-08-23: the raw wins —
`xmp::owns_sidecar`, TODO #85.)

## Tier 2 — correctness / consistency

19. *(Residue only — the main finding is fixed.)* **Welcome tiles' thumb://
    URLs may be unversioned.** The thumbnail handler serves `max-age=604800,
    immutable`; the grid and drawer URLs carry `&v=<mtime>` (`thumbVersions` and
    `noteThumbVersions` in `ui/main.js`), but Welcome's tiles pass the path with
    no frame `epoch`, so a changed file there can show a stale thumbnail until the
    cache expires. Fix: add `epoch` to the Welcome cards and call
    `noteThumbVersions` in the Welcome render. Not rechecked in the running app.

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

## Tier 4 — structure / duplication (fix opportunistically)

31. `migrate.rs` re-implements accessors as raw SQL; already drifted
    (INSERT OR IGNORE vs UPSERT; missing recents cap). Share
    `fn *_tx(&Transaction)` forms.
33. The media-extension predicate: `storylight_ingest::is_media_path` is the public
    one; `storylight_library`'s private `is_media`, ingest's private extension
    check and the decodes module's `is_photo` still carry their own. Use the one.
35. DevelopEdit's field list exists in three places (the struct, xmp.rs's string
    keys, develop.js's sliders). A renamed slider can no longer stop exporting to
    Lightroom unnoticed: the drift tests (`ui_facts_are_current`, tools/ui-smoke
    contract-values.js) fail on it. What remains is the idea of moving the struct
    to the catalog crate and deriving the crs mapping (todo #774, dropped: no behaviour).

## Noted, not bugs

- (#39) The flag path's inline `if ms > 20.0` before `applog::perf`
  (now `app/src-tauri/src/mutations/flag.rs`, the `flag/set` receiver) is deliberate, not a re-implementation: `perf`
  logs an INFO line on every call under budget, and culling fires this per
  keystroke, so the check keeps the log quiet unless the budget is blown.

- Float-raw `*f as u16` truncation (black float DNGs) is pre-existing behavior
  the plan explicitly said to preserve. It has not been filed as a todo (it also
  runs in the full-resolution path now); file it with the full-quality demosaic
  work.
- The `xmpDM:pick` LR ≥13.2 interop claim in xmp.rs comments/docs is from
  verified web research but has **not** been confirmed against a real LR
  install — the standing "run the real LR interop test" loose end covers it.
