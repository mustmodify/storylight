# Import screen and Import card redesign: the build plan

Builds the requirements R1 to R24 in `import-flow.md` section 8 (JW, 2026-12-19). Read that section first; this
file says how. One dev, in slices; each slice lands on its own through the Code Reviewer with its ui-smoke count.
R17 to R19 (the destination controls) are slice 6, as JW picked them (item 418); slices 1 to 5 keep today's Folder
field until slice 6 replaces it.

**Settled since section 8 was written:** the button and the closing line both say **"Start Import"** (JW, item
419). R24's line is "Click 'Start Import' below to start."

**Keep it cheap to change** (section 8.6): R5, R10, R19 and R22 will move after JW sees them. Put their looks in
CSS classes and variables, not in markup branches.

## Where the code is

- `ui/main.js`: the Import screen. The event row's buttons are built around line 1331 ("Add to Import" /
  "In the import · remove"); the Utilities menu is put in `#import-actions` around line 2871; the source line is
  drawn into `#devices` by `loadDevices`.
- `ui/import_basket.js`: the card (`renderBasket`, `basketStepBodyHtml`, `importBasket`). Today it is an accordion
  of three numbered sections, with `basketState().open` listing the open ones.
- `ui/state/transforms.js`: the `import.basket.*` view-state transforms (the basket lives in view state,
  `view.import.basket`, `docs/design/view-state.md`).
- `ui/import_dups.js`: `importShots(g)`, the shots an event imports (today: all but the skipped duplicates).
- `ui/index.html`: the styles (`#view-import`, `.import-basket` near line 317; `.choice` near line 29;
  `.settings-pane .sub-setting` near line 1568; `.collection-title-input` near line 896).
- Patterns to reuse: Develop's group buttons (`renderDevelopTabs`, `ui/develop.js` ~2101: `.nav-tab.choice`, an
  icon from `HEADER_ICONS` above the label); the choice convention (`ui-conventions.md`); the settings indent
  (`settings-pass.md` item 3).

## Slice 1: the Import screen (R1 to R6)

- R1, R2: a title "Import Photos" and the help text, above `#import-actions`, in `index.html` (static). R2's
  add-folder button: read its real name from the Library screen and put it in the text.
- R3, R4: the source line reads "Import From: CFexpress B D:\ · 136 files · 7.3 GB" and sits on one flex row with
  Utilities, centred vertically. Move `#import-actions` into the same row as `#devices`, or give both one parent.
- R5: an event in the basket gets the `.choice.on` look on its row's button (or a `.in-import` class on the row
  that uses `--choice-active-bg`; pick the one that reads better on several selected sets).
- R6: with an empty basket the button says "Import"; with the card open it says "Add to import"; an event in the
  basket keeps "In the import · remove". Same `basket-add` action either way.

Test: ui-smoke cases for the three button words and the title.

## Slice 2: the card's shell (R7 to R13, R8 with "Start Import")

- State: replace the accordion's `open` list with one `step` ("images" | "options" | "confirm"), a transform
  `import.basket.step.set`, and drop `import.basket.step.toggle`. A stored basket that still has `open` (view
  state from before) starts on "images".
- Heading, drawn on every step, above the step buttons:
  - an X in the top-right corner (it does what "Clear import" does today; "Clear import" goes away);
  - the title field: the size and font of `.collection-title-input` (30px, weight 500), with an always-drawn bottom
    border only (no box);
  - the summary: "Importing 412 photos · 17 GB · D:\…\Camille" (the folder is the chosen target, else the
    default from `ingest_destination`, which `basketFillDefaultFolder` already asks for);
  - more padding around it all.
- Step buttons: three `.nav-tab.choice` buttons, an icon above the label: Images (`photo`), Options
  (`adjustments`), Confirm (`check`); add the icons to `HEADER_ICONS` if missing. The shown step is `.on`.
  Clicking any step goes there (no locking).
- Footer: Previous (left, `.btn`, a left-arrow icon, hidden on Images) and Next (right, `.btn`, right-arrow) or,
  on Confirm, Start Import (right, `.btn.primary`, the import icon). Start Import calls `importBasket`, as the
  Import button does today.
- R9, R10: subheadings lose their numbers and get a `.basket-sub` class: bold, about 1.15em, 6px bottom margin.
  Put the size and weight in two CSS variables so JW's choice (R10 is open) is a one-line change.
- R12: the card gets right padding (16px, the same as its left).
- R13: "Rename images" and "Folder" sit under their checkbox with `.sub-setting` (its indent rule, moved out of
  `.settings-pane` so both screens share it), at a normal input size (about 28ch, the Settings screen's size).
  Don't make them tiny.

Test: ui-smoke: step switching; Previous hidden on Images; Start Import only on Confirm; the X empties the basket.

## Slice 3: step 1, Images (R14, R15)

- The "What's in this import" list (event, count, remove) goes at the top of the step, then the photos.
- Show every photo of the import, not today's 12-photo sample (`basketThumbsHtml` uses `sampleAcross`). Keep
  `loading="lazy"`; an import of 1,800 is fine as lazy images.
- Exclusion: basket state gets `excluded: string[]` (the shots' paths), with a transform
  `import.basket.exclude.set {path, on}`. Add one function `basketShots(g)` = `importShots(g)` without the
  excluded paths, and use it everywhere the import counts or copies: `basketStatsHtml`, the summary, the rename
  preview, the confirm count and the `shots` that `importBasket` passes to `runImport`. The main source list
  keeps using `importShots` (an excluded photo shows normally there).
- In the card a tile shows an X on hover (excludes it). An excluded tile is greyed (opacity about 0.35) and shows
  a "+" on hover (puts it back). Removing an event from the basket drops its excluded paths too.

Test: ui-smoke: an excluded path is not in the shots `importBasket` sends, not in the count, and is back after "+".

## Slice 4: step 2, Options (R16, the kept choices)

- The step's subheading reads "Where do you want to store these images?" and today's Folder row sits under it
  until slice 6 replaces it.
- Then Delete from card, Rename images, Auto color correction, Auto white balance, as today, restyled per R9, R10
  and R13. Their help lines stay.

## Slice 5: step 3, Confirm (R20 to R24)

- R20: the same photo grid as Images (the same function; the X and "+" still work).
- R21: clicking a photo opens a light modal to the left of the card (over the source list, not over the card),
  the image large, with a "Camera Preview" chit in a corner. Use the same source the card's tiles use
  (`thumbSrc(path)`, the camera's embedded preview); if that is a small size, ask for the embedded preview at full
  size from the same path rather than adding a decoder. Esc, a click outside or the X closes it.
- R22: "Import and:" becomes two `.choice` buttons, "Go to the new collection" and "Stay on the import screen",
  the shown one `.on`; wider than tall (padding 8px 18px), at the larger size.
- R23: a bullet list of what will happen, built from the options, with real paths; a step that won't happen is not
  listed:
  1. Create the folder `<target>` (only when it does not exist yet);
  2. Copy 412 files from `<card root>` to `<target>` (renamed `<name>-1 …` when Rename is on);
  3. Check that every copy matches its original;
  4. Add them to the library as the collection "<title>";
  5. Auto color correction / Auto white balance (when on);
  6. Delete the originals from `<card root>` once every copy is checked (when Delete from card is on).
- R24: under the list, "Click 'Start Import' below to start." While the import runs, today's "Importing…" note
  takes the list's place.

Test: ui-smoke: the list leaves out Delete and Auto lines when they are off and names the target path.

## Slice 6: the destination controls (R17 to R19), as JW picked (item 418, 2026-12-19)

JW's pick, under "Where do you want to store these images?":

- **Collection tiles (R17)**: one tile per place an import can go (the listed library folders an import may land
  in), drawn like Develop's mask tiles (`.mask-tiles` / `.mask-tile`: an icon above the name, the drive or root
  as a small note under it). The chosen one has the **active fill only** (`--choice-active-bg`,
  `--choice-active-text`, as Develop's Masks button), **no bottom bar**. JW expects no more than about three, so
  tiles, not a dropdown. Shown only when there is more than one; it starts on the one used last.
- **"Into subfolder"**: a checkbox, then **one** text box on the same line (about 220px, a normal field) holding
  the whole subfolder path, e.g. `2026` or `2025/Africa` (`/` separates levels). It offers the paths used before
  under the chosen collection as suggestions (a datalist or the app's own suggestion list), and accepts a new one,
  which is marked "new folder" beside the box and is made when the import runs. Unchecked: the box is disabled
  and the import goes straight into the collection. No separate "Add folder" button.
- **The full path** under the line, small and monospaced: `<collection>\<subfolder>\<import name>`; it is the
  `dest` the import gets (replaces today's Folder row and Choose… button).
- **Defaults (R18)**: per collection, the subfolder path the last import into it used, and whether the box was on.
  Stored when an import starts (not when it is set up). Keep it with `import_destination` in settings unless that
  is awkward; a Rust change, so it needs the full crate test counts. The suggestions come from the paths stored
  there plus the folders that already exist one and two levels down (an async request; never block the page).
- The summary in the card's heading (R11) and the steps list (R23) show this same path.

Test: ui-smoke: the tile row is hidden with one collection; the active tile has no changed bar; a typed new path is
marked new and reaches `runImport` as `dest`; the box disabled means `dest` is the collection itself. Rust: the
last-used path is stored per collection and read back.

## Rules for this work

- No dev launches; JW sees each slice in his next build, which the Code Reviewer routes.
- Nothing may block the page's thread: the folder listing and the preview load are async.
- Slices 1 to 5 are UI only; slice 6 touches Rust.
