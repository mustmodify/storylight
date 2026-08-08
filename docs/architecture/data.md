# Architecture: the data model & where state lives

Up: @ARCHITECTURE.md · Source: `struct Ledger` in @crates/ingest/src/lib.rs

The single most important thing to understand: **there is no catalog database
yet.** Everything persistent is one JSON file plus a couple of content-addressed
caches. Building the real catalog (SPEC calls it `.slcat`, SQLite — @docs/SPEC.md
§L-5.1) is the next major milestone, and most of the notes below are really a
description of what that catalog will need to absorb.

## The hierarchy

```
catalog ─┬─ collection (a folder on disk = one imported shoot)
         │     └─ grouping (a run of similar frames; drawn as a pile)
         │           └─ image (one file)
         └─ …
```

"Library" is the UI's word for the catalog. A *grouping* is derived
(clustering + user edits), not a folder. See @docs/architecture/library.md.

## On disk

| What | Where | Notes |
|---|---|---|
| The ledger | `%APPDATA%\Storylight\ingest-ledger.json` | all app state; read/written whole |
| Thumbnail cache | `%LOCALAPPDATA%\Storylight\thumbs\<blake3>.jpg` | keyed by path+mtime+size |
| Sharpness cache | `%LOCALAPPDATA%\Storylight\sharpness\<blake3>.txt` | two floats per frame |
| **Develop edits** | **nowhere** | in memory, lost on close |

## The ledger

`struct Ledger` (@crates/ingest/src/lib.rs) is loaded with `load_ledger()` and
saved whole with `save_ledger()` on every mutation. Fields:

- `imports` — per-event import records (destination, verified flag, content
  hash, extra copies).
- `names`, `merges`, `splits` — event-level edits (import screen).
- `grouping_names`, `grouping_merges`, `grouping_splits`, `grouping_piles` —
  grouping-level edits (library). **Piles are the authoritative one** — sets of
  filenames that override clustering and survive re-clustering.
- `collections` — folders registered directly (not from a card).
- `recent_collections`, `recent_photos` — home-screen recents (deduped, capped).
- `settings` — library root, folder template, gap seconds, verify-on-copy.

## Keys (the subtle bit)

Identity has to survive re-scans, re-inserting a card, and shooting more into a
shoot. So:

- **Event key** = `volume serial | first filename | start epoch`. Excludes the
  file count on purpose, so a name survives adding frames; a separate content
  hash flags "frames added since import".
- **Grouping key** = `collection path | first filename`.
- **Pile** is identified by the *set of filenames* it contains, not a key —
  which is exactly why it is robust to re-clustering while merges/splits (keyed
  by fragile auto keys) are not.

## Invariants to preserve

- **Never write to a source card.** All state is app-side. (@docs/architecture/ingest.md)
- **Verify before you delete.** Both `delete_from_card` and the "new collection"
  move require a hash-verified copy first. (@docs/architecture/library.md)
- **Originals are read-only** except explicit user-invoked move/delete, and
  delete goes to the Recycle Bin. (@docs/SPEC.md §N-4)

## When you build the catalog

Fold the ledger into it: import records and recents are catalog concerns, and a
whole-file JSON read/write will not survive concurrent access or 500k images. The
thumbnail/sharpness caches can stay as content-addressed sidecars or move into
the catalog's preview store. Develop edits become rows keyed by image, mirrored
to LR-compatible XMP sidecars per @docs/SPEC.md §P-4.2, L-5.3.
