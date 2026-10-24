# Code review — foundation implementation (676a62b..HEAD)

> **STATUS, 2026-10-18.** Open: #19 (Welcome tiles' thumbnail URLs), #31 (migrate.rs, the one-shot ledger import),
> #33 (the media predicate's remaining copies), #35 (the DevelopEdit field list; pinned by tests). Every other finding of the review
> was fixed and removed; the fixes and their reasons are in the commit messages, and the original numbering is kept so those messages still
> resolve (gaps are fixed items, not lost ones). `TODO #N` below means todo N in the dev store (`todo_list {id: N}`) or, for the early ones,
> docs/old/TODO-2026-08-29.md. On 2026-10-18 #21, #29, #36 and #38 were found fixed and removed; #19 was not re-checked in the running app.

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

None open. (#21, sidecar seeding parsing every .xml before the freshness check, is fixed: `seed_dir_from_sidecars` stats every sidecar first,
skips the folder when its stat signature matches the last seed's gate, parses with no lock held, and writes the folder in one transaction.)

## Tier 4 — structure / duplication (fix opportunistically)

31. `crates/catalog/src/migrate.rs` is the one-shot import of the retired JSON ingest ledger and re-implements the catalog's accessors as raw SQL
    (INSERT OR IGNORE vs UPSERT; no recents cap). It runs once per old ledger and never again. Under the pre-release rule
    (nothing to migrate) the cleaner fix is to delete it with the ledger structs, not to share accessors with it. Not done: the call is the Tech Lead's.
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
