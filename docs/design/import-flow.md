# Import: go to the collection right away, cull while the files land

**Status:** v1.5, **I1 built 2026-09-13 (Dev-3, #559)**: lane A (the collection row, the early reply, `ingest://done`, the 250 ms `photo.added` batches in `app/src-tauri/src/landing.rs`, `Catalog::photo_add`, `ing::import_group_landing`) and lane B (the importing header, appended tiles with the staggered fade, the throttled passes in `ui/library.js`); the rescan of section 3.2 is the incremental scan run by `regroupImporting`. I2 (Phase D) is still to do. v1.5 (2026-09-12; JW: the first grouping pass waits for 10 photos. v1.4: JW: arrive first as singles, group a moment later, both visible. v1.3: JW: new tiles fade in staggered, 200 ms each, 50 ms apart. v1.2: review: rows written per 250 ms batch in one transaction, the fact after the commit. v1.1: multi-select dropped by JW), planner, for the
Code Reviewer, then a builder. JW's words (2026-09-12): "once we start an
import, moving to the collection screen and showing images as they appear so
I can get started with filtering / grouping / etc." and "Let's just not worry
about multi-select. As long as I can import a second group of images into the
same folder, which is rare, I would rather focus on the 'moving to the
collection right away' part since that annoys me every time." Pairs with
#558 (size-and-header check during import; the verify of every copy as a background job)
and with #45 / per-photo-scheduling.md Phase D (import pushes each committed
file).

## 1. In plain English

You name an event and press Import. The moment the copy starts, Storylight
takes you to that collection in the Library. Photos appear in the grid as
each file is copied and checked, in capture order, so they append at the end
and never move what you are already looking at; draft stacks form around them
as they arrive. You flag and group while the card is still copying. The
header shows how far the copy is, and the full verify (#558) runs behind
it if the setting is on. A second event can still go into the same folder,
rarely, by choosing that folder as the destination; the collection is the
folder, so it simply grows.

## 2. What exists today

| Piece | Where | Today |
|---|---|---|
| Import | `ingest_cmds.rs` `ingest_import` | one event per call; runs `ing::import_group` as an `Action` job; emits `ingest://progress` per file; **the catalog's collection row and the post-import analysis are created only after the whole copy**; the `verify` chore (#558) starts after the record is written |
| The screen | `ui/main.js` `runImport` (~1030) | `await invoke("ingest_import")`, buttons disabled meanwhile, `showDone` with "Open collection" at the end; `overrideDest` already lets an import go into a chosen folder (Finish import uses it) |
| Photos in the catalog | `library_cmds.rs` `persist_and_read` → `Catalog::load_images` | written by the first Library scan of the folder, not by the import |
| The grid | `library_cmds.rs` scan, `ui/library.js` | opening a collection scans the folder and **streams partial stacks** as fingerprinting continues; `persist_draft_stacks(..., incremental)` exists |
| Planned | per-photo-scheduling.md (#45) Phase D | "Import pushes each committed file at Background with the full Want" |

The pieces are there: streaming stacks, incremental persist, per-file progress,
a chosen destination. What is missing is the order of events: the collection
exists at the start, the screen leaves at the start, and each file announces
itself.

## 3. Design

### 3.1 The collection exists from the first byte

the row `ingest.import.run` (was the Tauri command `ingest_import`, #1074) does, in this order, before the copy:

1. the folder is created and the import record written as started (today);
2. **the collection row is added now** (`collection_add`, with the name), not
   after the copy, so the Library can open it; its header reads "importing
   0 of 1797";
3. the command **returns at once** with the destination; the copy runs on as
   the job it already is. The screen no longer awaits it.

`ui/main.js`: on the reply, `openCollection(destination)`: the Library view
for that folder, grid empty but for the header and the count. The Import
screen keeps its per-event progress for anyone who goes back to it, and its
"already importing" path is unchanged. A second event imported into the same
folder (`overrideDest` pointing at an existing collection folder) opens that
collection the same way; `collection_add` already dedupes by path.

### 3.2 Each file announces itself

After a file is committed (copied, size and header checked, renamed from
temp; #558), the import:

- is collected into a **250 ms batch**; the batch writes its `photos` rows
  in **one transaction** (`photo_add` takes a list; path and capture time
  from the file's mtime, as the scan would) and, after that commit,
  publishes one fact, `photo.added { collection, paths: [...] }` (name:
  §7). So a fast card raises at most four facts and four transactions a
  second, not 1,800 of each, and a P press never queues behind a run of
  single-row writes on the one writer (review; the contention #45 exists to
  cut).

The grid's receiver for `photo.added` appends the new frames to the open
collection in capture order (card files copy in filename order, which is
capture order, so they land at the end and the stacks you are looking at do
not move) and hands them to the grouping scan as an increment.

**How this meets #45.** per-photo-scheduling.md is the plan JW remembers as
"updates the library in small sets": background catalog writes go through a
sink in small batches (`CatalogSink`, ≤ 200 rows / 500 ms) so a flag never
waits long for the writer, and its Phase D has the import push each committed
file at `Background` with the full `Want` (fingerprint, thumbnail, stats), so
stacks form and the first open is warm. This plan's per-file announce is the
front half of Phase D: the row and the fact. Until Phase D lands, the fact
triggers today's incremental rescan of the folder, throttled to once per 2 s
while an import runs (the Phase A version); when Phase D lands, the push
replaces the rescan and nothing here changes but the cost.

**Arriving, visibly** (JW, 2026-09-12: "a visual effect that shows them
arriving either one at a time or a few at a time, which will reduce the
sense of jitter. Or if not one-at-a-time then fading in over 0.2s every
0.05s (or whatever) so I can see it's 'in progress'"). A batch's new tiles
do not pop in together: tile *i* of the batch starts its fade-in *i* × 50 ms
after the fact arrives and fades over 200 ms (opacity 0 → 1, no movement),
so four files land as a steady trickle over a third of a second and the next
batch, 250 ms later, overlaps the tail of this one. If a batch is larger than
five, the stagger shrinks to `250 ms / n` so the batch is fully in before the
next arrives; nothing queues up. The numbers live as CSS custom properties
(`--arrive-fade: 200ms; --arrive-step: 50ms`) so they can be tuned without a
rebuild. Tiles already on screen never move or re-fade when a batch lands;
only the appended ones animate. **Arrive first, group second** (JW,
2026-09-12: "I _like_ the idea of photos arriving and then being grouped
once I have seen them arrive. Feels like progress."): a new photo lands as a
loose single at the end of the grid; the grouping pass that follows (the
throttled rescan now, Phase D's push later) folds it into a draft stack a
moment later, with the stack's usual slide-and-merge. **The first grouping
pass waits for the first 10 photos** (JW, 2026-09-12: "grouping happens
before anything else which doesn't make sense. Maybe it should start after
the 5th or 10th image"): opening the empty collection runs no scan; the
first pass runs once 10 photos have landed (or the import ends sooner), and
after that at most once every 2 s. The 10 is a constant beside the 2 s. The
two steps are meant
to be seen as two steps; do not hide the single by waiting for its stack. The
Develop and stack views ignore the fact
(a photo arriving behind the one you are editing changes nothing there).

Flags, names and stacks made meanwhile are ordinary catalog state keyed by
path; nothing the import does later touches them (`load_images` only fills
missing capture times).

### 3.3 Progress, done, and the verify

- The header's Tasks pill shows the import as today; the collection header
  shows "importing 412 of 1797" from the same `ingest://progress` events and
  switches to the photo count when the job ends.
- When the copy ends, the import record is finished (today's code), the
  post-import analysis chore starts (today's code; Phase D makes it
  redundant later), and, when the #558 setting is on and files were copied,
  the `verify` job starts. The import's reply comes before the verify, so the
  Import screen's "done" card says "Copied" with a line "verifying file N of
  M" (from `ingest://verify-progress`) until the job ends. Then, once the
  record read again after `ingest://verified` says verified, it says
  "Imported and verified" with Delete from card (not for an extra copy); a
  copy that failed the check is listed in red ("N copies failed
  verification: names") with a Copy again button (Finish import into the same
  folder: both sides are hashed and a file that differs gets a numbered
  copy); copies moved away since are counted, dim, as not checked. With the
  setting off, or nothing copied, there is no verifying line: "Copied", or
  "Imported and verified" when every file was already there. The event's row
  reads "Imported & verified", "Copied, verifying…" while this session knows
  the job runs, or "Imported, NOT verified" with a Verify button for a
  finished, complete record that is not verified (it works with the setting
  off too, and is the way back when the job never ran or was cut off). The
  card and the row repaint in place when `ingest://verified` arrives
  (docs/app.md, Import).
- A file on the card that is itself broken (0 bytes, or cut short because the
  card was pulled or the battery died) is not refused (JW, item 106): its
  faithful copy is published as it is and listed in the outcome's `warnings`
  (what the "done" card is built from), not in `failures`. It is one of the
  files that landed, so the event can still be verified and Finish import has
  nothing left to copy.
- An import that dies part-way is already handled ("imported, NOT verified",
  Finish import): with the collection created up front, the Library shows the
  files that did land, and Finish import appends the rest the same way.

### 3.4 What does not change

- One import at a time per key; two shoots still queue behind each other on
  the card (the `Io` resource).
- Delete from card still needs a verified import of the event and checks
  every file.
- Storylight never writes to the card.
- No multi-select of events (JW, 2026-09-12); merge and split stay as they
  are.

## 4. Files

| File | Change |
|---|---|
| `app/src-tauri/src/ingest_cmds.rs` | the row `ingest.import.run` returns after creating the folder, record and collection row; the job continues; per-file `photos` row + `photo.added` fact from the progress callback (batched) |
| `crates/ingest/src/lib.rs` | `import_group`'s per-file callback gains the committed file's path and mtime (it has them) |
| `crates/catalog/src/lib.rs` | `photo_add(&[(path, captured_at)])`: one transaction per batch (`load_images` already upserts a list; this is that, called per batch) |
| `app/src-tauri/src/library_cmds.rs` | receiver for `photo.added`: append + incremental rescan (Phase A), later the Phase D push |
| `ui/main.js` (Import screen) | navigate to the collection on the reply instead of awaiting the copy |
| `ui/library.js` | append frames on `photo.added`; the "importing N of M" header |
| `docs/app.md` | the Import and Library sections |

## 5. Tests (fail first)

1. `the_collection_row_exists_before_the_first_file_is_copied` (app; a slow fake copy, the row is readable while it runs).
2. `ingest_import_returns_before_the_copy_ends` (app).
3. `each_committed_file_gets_a_photos_row_and_a_photo_added_fact_in_capture_order` (app; batched: three files in 100 ms are **one transaction and one fact**, the fact published after the commit; a flag written during the batch does not wait behind more than one transaction).
4. `a_flag_set_during_the_import_survives_the_import_finishing` (app).
5. `a_second_event_into_the_same_folder_grows_the_same_collection` (app).
6. ui-smoke: `starting an import opens the collection and the header reads importing 0 of N`; `a photo.added fact appends a tile at the end of the grid without moving the first tile`; `a batch of four arrives staggered: the fourth tile starts its fade after the first and every tile ends at full opacity`.

## 6. Order of work

**I1 (1–2 days): the collection up front and the per-file announce.** §3.1,
§3.2 Phase A version, §3.3; tests 1–6. Depends on #558 for what "committed"
means (size and header); build #558 first or together.

**I2: Phase D of per-photo-scheduling.md** replaces the throttled rescan with
the per-file push; no change to this plan's behaviour, only its cost.

## 7. Names for JW (one at a time, via the Code Reviewer)

- **N1** the fact a committed file publishes: **`photo.added`** (JW, item 101, 2026-09-12: "Hm... ok photo.added is fine").
- **N2** the collection header while copying: **"importing 412 of 1797"** (JW, item 102, 2026-09-12).
