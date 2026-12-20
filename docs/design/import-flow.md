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

## 8. The Import screen and the Import card, redesign requirements

**Status:** requirements only, **not built, not planned**. JW, 2026-12-19, working from screenshots of the
current Import screen and card. JW's words are the source; the wording below is his, tidied. Anything marked
**open** is for JW and the builder to settle together, with the screen in front of them. Nothing here is
scheduled: JW paused all work on it for token budget until he says otherwise. Pairs with `ui-conventions.md`
(the "active" button style, the step icons and the second-tier choice buttons from the Develop card, the
settings indentation from the Settings screen).

### 8.1 The Import screen (the source list; the red box "A" in JW's screenshot)

- **R1 Title.** The screen has no title. It reads **"Import Photos"**.
- **R2 Help text** under the title, JW's words: "Move files from an external source to your Librar(y/ies).
  Click "Import" next to a set you want to import and you will be given some options. At that time you can
  click on the same button to add other sets to the same import / library folder if desired. (We break
  images into sets based on time between images. You can change this time in settings.)" Then a second
  paragraph: "Note that if you want to add folders to your library manually, just put the folder in the right
  spot, go to your library, and click "{{the add-folder button's real name}}"." **Open:** JW does not remember
  the button's name; the builder reads it from the Library screen.
- **R3 "Import From:" label** to the left of the source (today "CFexpress B  D:\ · 136 files · 7.3 GB").
- **R4 Alignment.** The source and the Utilities button sit on one line, aligned (today the source is lower
  than Utilities).
- **R5 Selected sets use the "active" style** picked for buttons: every set that is in the import is drawn
  with it. JW: "I'm not sure how this will work but let's try."
- **R6 Button wording.** With no set in the import, each set's button says **"Import"**. Once the import card is
  open, the buttons that said "Import" say **"Add to import"** (they say what they now do). A set already in
  the import keeps its "In the import · remove" form.

### 8.2 The Import card: a multi-step card

- **R7 Three steps, one at a time:** **Images, Options, Confirm.** Same icon-and-button step mechanism as the
  Develop card. Today everything is on one screen.
- **R8 Buttons at the bottom:** **Previous** (left-justified, shown only when there is a previous step) and
  **Next** or, on the last step, **Start Import** (right-justified). Both with icons.
- **R9 No numbers in the subheadings** (they were meant as step numbers; the step buttons now do that).
- **R10 Subheadings look like subheadings** (today they are body text): bold or larger, with bottom margin or
  padding. **Open:** JW wants to see options (bold, bigger, or both) before choosing.
- **R11 The card's heading** sits above the step buttons and stays on every step:
  - an **X**, docked in the corner, to close the card;
  - an **editable title**: the field that collects the event name today is not title-sized. About 3x the
    font, matching the font of a collection's title; **an underline only, not four walls, and always drawn**
    so it is plainly a field (a collection's title shows the underline only on hover);
  - the **summary**, reworked to **"Importing # photos · 17 GB · {{destination folder}}"**;
  - more room all round; JW: "Currently feels cluttered. I don't need a LOT of room, but definitely more."
- **R12 Right margin.** The card has none; it needs one.
- **R13 Text fields** ("Rename images", "Folder") are far too big. They take the same **settings indentation**
  JW asked for on the Settings screen, and the normal field size. JW: it is easy to make these too small too;
  keep them comfortable.

### 8.3 Step 1, Images

- **R14** "What's in this import" (the list of event date-times with their photo counts and remove links)
  moves to the **top** of the step, above the images.
- **R15 Excluding a photo.** Hover an image in the card and an **X** shows; clicking it takes that photo out of
  the import. The excluded photo is **not imported**, shows **normally (not greyed)** in the main source list,
  and shows **greyed out** in the card; hovering the greyed tile shows a **"+"**, which puts it back.

### 8.4 Step 2, Options

- **R16 The folder question** reads **"Where do you want to store these images?"** (replaces today's
  instructions).
- **R17 Which collection.** When the import could go into several collections, start with a **dropdown of those
  collections**.
- **R18 What the catalog must keep.** For each collection, store **the parent folder that the most recent import
  into it was deposited in**; the defaults below come from it.
- **R19 The destination controls: settled (JW, item 418, 2026-12-19): collection tiles in Develop's mask-tile look
  (active fill, no bar), then an "Into subfolder" checkbox with one path box (`2026`, `2025/Africa`); see
  `import-redesign-plan.md` slice 6.** JW's first sketch, kept for the record:
  - an **"Into Subfolder"** checkbox on the next line; when checked, a dropdown to its right goes from
    read-only/blank to active and lists **all folders inside that collection**; the line defaults to what was
    used last time for that collection (JW's case: `2026`, followed by a text " / ");
  - then a **dropdown of the folders there, defaulting to the last one used**;
  - then an **"Add folder"** button after it.
  The Options step also keeps today's choices (Delete from card, Rename images, Auto color correction, Auto
  white balance), restyled per R9, R10 and R13.

### 8.5 Step 3, Confirm

- **R20 Images again**, unchanged from step 1 (R14's list is not repeated).
- **R21 Preview.** Clicking an image shows a **light-weight modal to the left of the card** with that image
  shown large. It uses the **camera's embedded preview** (JW assumes that is the fastest) and carries a
  **"Camera Preview" chit** somewhere on it.
- **R22 "Import and:" choice** ("go to the new collection" / "stay on the import screen"): the radio buttons
  become the **button-as-choice control from the second tier of the Develop screen**. There are only two, so
  keep that styling at the larger size and **wider rather than square**. **Open:** JW: "IDK whatever you think
  and we'll adjust."
- **R23 Steps list.** A bullet list of what the import will actually do, in order, with the real paths, for
  example: create folder `D:\…`; copy files from `E:\…` to `D:\…`; verify each copy is completely correct;
  update the database; (if the option is on) remove the files from `E:\…`. The list is built from the chosen
  options, so a step that will not happen is not listed.
- **R24 Closing line:** **"Click 'Start Import' below to start."** (JW, item 419: the button and the line both say "Start Import".)

### 8.6 Not decided here

R5 (will the active style read well on many selected sets), R10 (heading style), R19 (the whole folder UI) and
R22 (the choice control's shape) are all expected to change after JW sees them. Build them cheaply enough that
changing them is easy.
