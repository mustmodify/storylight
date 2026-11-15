# The collection shortlist (#839): a plan, before any code

Status 2026-11-01: slices 1-2 landed, slice 4 built (palette, right-click, Claude tool). (Plan of 2026-11-01, Dev-1, board after 2465, follows.) JW (culling Pisgah Walk, 55 picks of 349):
"I can't publish 55 images ... I really must have a process for picking the ones to publish from what remains ... I don't want it to
disrupt the 'stack' idea." Then: a collection has a **shortlist**; a **View** button shows **Stacks** or **Shortlist**; the
shortlist "does not show stacks. It shows just the images"; double-click goes to the tiles on the left and the preview tile. The key
is **S** (board 2461: "let's stop using it to create stacks"). v1 is one shortlist per collection: no names, no catalog-wide list,
no target count, no export (each its own todo when JW asks; noted in docs/DECISIONS-TO-REVIEW.md).

Read from main `81e0376e` (a survey by file and function; line numbers move, function names are stable).

## 1. The model to copy: flags

A flag is a column on `photos` (path-keyed: `path` lowercased and forward-slashed, UNIQUE NOCASE; a photo belongs to one collection;
reads are scoped by a path-prefix range, `flags_under(dir)`), written by a command (`photo.flag.set`, handler `mutations/flag.rs`)
as an **Op** (`Op::SetFlag`, in `crates/catalog/src/ops.rs`: `apply` returns the inverse), recorded by `history::record` so
**undo/redo is free** (`history.undo` re-applies the ops; the conflict check uses `last_change`), published as a **fact**
(`photo.flag.changed`), read into the UI by `library_flags(dir)` into `data.photos[pathKey].flag`, repainted by one `SL.render` diff.
The key rides the registry (`Binding { action, keys }` in `commands/mod.rs`), the UI `KEYMAP` and the palette word table.

## 2. Storage: its own table, path-keyed, like `score_edits`

`shortlist(path TEXT NOT NULL COLLATE NOCASE PRIMARY KEY) WITHOUT ROWID` (template: `v25_score_edits`). Collection scope comes from the
path, as for flags (`shortlist_under(dir)`, prefix range, subfolders included as flags are). **Not a column on `photos`**: a column
would hit the `photos_edited` trigger (bumps `edited_at` and dirties the XMP sidecar) and the drain would write the shortlist into
sidecars; the shortlist is catalog-only (it is a publishing worklist, not Lightroom data), so a table beside `score_edits` touches
nothing else. Independent of stacks and flags by construction: it is keyed by the photo's path, and no stack, flag or cover change
reads or writes it; "Reset to drafts" and a restack leave it alone.
- Schema step: claim the number first (`schema_claim_add`), `CURRENT_VERSION` 31 -> 32, `32 => v32_shortlist`, never edit a shipped arm,
  no migration (pre-release); the ladder test (`a_catalog_migrated_from_v1_has_the_shape_of_a_fresh_one`) and the fresh `SCHEMA` agree.
- It must travel with its photo: the new table joins the re-root loops (`lib.rs` ~2233, ~2306 next to `score_edits`), the photo-rename
  step (~3711) and MoveFiles/relink, and `new_collection`'s adoption test (`adopting_files_carries_their_flags_edits_and_recents`)
  gets a shortlist case.

## 3. The command, the Op, undo

`photo.shortlist.set` (naming rule resource.property.verb; params `{paths, on}`), `Op::SetShortlist { path, before, after }` with
the inverse the way `SetFlag` has it (no change = `Op::none()`), a `targets` key `(path, "shortlist")`, a `Fact::Shortlist`, one
transaction, history scope `LIBRARY`, label "Add 3 photos to the shortlist". **One undo step per toggle of any number of photos**
(like flags). The handler refuses a non-media path as `flag.rs` does. A Claude tool (`photo_shortlist_set`) is a later slice.
Every `match` over `Op` and `Fact` gets an arm (ops.rs `targets`, `photos()`, `same_leaf`, `facts`, `sort_key`; `publish_facts`;
the history reply); the registry-shape test that counts bound actions is bumped.

## 4. The key: S, and what S was

`S` today is the **stack** action: from the collection grid it opens the first selected stack (library.js ~5499), in the drawer it
is part of back/stack. It moves to **shortlist** (the Tech Lead's 2461: the `stack` keymap action loses S; stacking itself stays on
drag, right-click and the palette; a saved override that mapped S to stack is dropped for S only). Consequences, for the plan:
- the compiled `KEYMAP` default, `KEYMAP_LABELS`, `CULLING_ACTIONS` (Settings > Culling shows the new row), the registry binding and
  `tools/ui-smoke/rust-facts.json` (the contract check compares them) all change together;
- **the "open the selected stack from the keyboard" key goes away**: **Q1** (below) asks JW what opens a stack from the keyboard now
  (Enter is Edit, E is Edit; Space? or double-click only?);
- S acts on the same targets as P/X/U: the grid selection (a selected stack = all its frames, exactly as `applyGridFlag`), the drawer
  selection or the focused frame (`applyFlag`), the preview, full view (`fullViewFlag`'s capture-phase handler must get the key or the
  drawer would also act), winnow, and Develop's current photo. It **toggles**: if every target is on the shortlist, S removes them,
  else adds them (the UI reads the store and sends `on: true|false`; the bus has no "toggle"). A right-click item "Add to
  shortlist" / "Remove from shortlist" and a palette word (`shortlist`, `needs: collection`) follow in slice 4.

## 5. Reading and showing it

- `library_shortlist(dir)` (like `library_labels`) -> the paths on it; `data.photos[pathKey].shortlisted` via `defField`; fact
  `photo.shortlist.changed` -> one transform (+ a case in `tools/state-test/cases.js`, which the run requires per transform type).
- **The mark.** No corner of a stack card or a drawer figure is free (top-right: count/flag badge; top-left: change dot; top-centre:
  HDR; bottom-left: DNG; bottom-right: stand-in dot; left edge: colour label). Proposal: on a **drawer figure** the mark sits on the
  line UNDER the photo, in `.tl-mark` beside the flag badge (it covers no pixels of the picture); on a **single** card in the
  grid and in the Shortlist view it is a small bookmark glyph left of the flag badge in the top-right group (one mark per photo
  there, so nothing to fight); in the preview and the full view the info line says "Shortlisted". It must survive `sc-tiny` (the
  64 px column rule from #835): below that width it is hidden like the name. A **stack tile** shows nothing in v1 (**Q3**).
- The count: the collection header's meta line gains "15 on the shortlist" when there is one.
- **JW's note (board 2468)**: no per-stack "N shortlisted" count; "I'm not actually sure right now that I want shortlisted and stack
  views to mix at all. But we can try what we have for now." So the mark shows on tiles in both views, and **whether it shows in
  Stacks view is ONE condition in one function** (`shortlistMarkShown(view)`), so dropping it from Stacks view later is a one-line
  change. His doubt is recorded in the todo as an open question for after he has used it; Q3 below is therefore answered (no count).
- **The Filter card gets "Shortlisted" (board 2469)**: a toggle beside the flag choices (`filterCardHtml`, `framePassesFilter`,
  `FILTER_LETTERS`). It NARROWS (AND) the flag choice: Shortlisted + Picked = the shortlisted photos that are picked; Shortlisted alone =
  all shortlisted photos, any flag; off = today. It works in Stacks and in Shortlist view, with its count in the card as the flags have;
  a stack under it shows only its passing frames (`filterStacks` already reduces them). Tests: `framePassesFilter` covers the
  combinations; ui-smoke checks Shortlisted + Picked shows exactly the intersection. It lands with slice 1 (it needs only the store field).

## 6. The View control and the Shortlist view

> **Superseded by #900 (2026-11-08):** the Shortlist view no longer exists. The collection's View card is Stacks | Grid | Bento; Grid and Bento show every photo the Filter lets through, and the shortlist is only the Filter's Shortlisted box. The synthetic-stack machinery below is now the Grid's (key `(grid)`, `SLState.gridStack`).


- **Where**: the collection header's `.actions-main` row (`renderCollectionNow`, built with `headerMenuHtml`): a new `View` button
  (the `view` icon exists) with a card holding two radios, **Stacks | Shortlist** (new radio names, so they never collide with the
  stack drawer's View card, whose `data-view-size`/`data-view-mode` stay). The docked collection bar clones every `.hmenu`
  automatically, so the new button docks for free. Marked `frame-only` like Sort and Filter.
- **Remembered per collection**: today view state is NOT per collection (`enterCollection` resets the sort on every entry; only "where
  was I" is saved, in `ui.location`). The choice is a per-viewer convenience, kept in `localStorage` keyed by the collection's
  path key (the way `loupeSize` is) and read on entering the collection; a collection with an empty shortlist falls back to Stacks
  and says so. (`ui.location` could carry it later; not needed to start.)
- **The Shortlist view is the stack drawer opened wide on a synthetic stack**, not a second grid component. There is no flat photo grid
  to reuse in the collection body, and the drawer already is one (`framePanel`: figures with flags, labels, scores, the stand-in
  dot, selection, shift/ctrl, drag, right-click, flag keys) and already becomes the **rail** at level 3 (the preview view: the
  drawer shrinks to a column on the left, the big tile on the right). A synthetic stack `{key: "(shortlist)", name: "Shortlist",
  frames: [the shortlisted frame objects, in the collection's sort order]}` gives JW exactly what he described: flat photos, double-click
  to the preview with the shortlist as the rail, next/prev walking only the shortlist (they walk `loupeFrames`), the flag filter
  applying through `drawerFrames`/`framePasses`, flags working as they do.
- **Hazards, each with its answer** (found by reading the code):
  1. `fact/stack.put` rewrites `data.stackOf[photo]` for every photo it is given: the synthetic stack must NOT go through it (the
     photo-to-real-stack index feeds reconcile and merges). It gets its own slot (`view.library.view = "shortlist"` plus a derived
     `shortlistStack()`), not `data.stacks`.
  2. The drawer's title/rename (writes a stack name), the stack Sort card, the Stack utilities card (auto-fix pooled, **Dissolve**),
     `winnowMount`, `publishOpenStack`, `noteStackFocus`, `rememberLocation` all assume a real stack and uuid: they are disabled
     or hidden for the synthetic one (a test per control), and `restore.identity` writes no `stack` for it (a restore lands on the
     collection grid, explicitly).
  3. `Ctrl+Left/Right` (neighbouring real stack) means nothing for it: disabled.
  4. `fullViewOpen` calls `fact/stack.put` for its stack (same hazard as 1): guarded the same way.
  5. The stack column beside the drawer: in Shortlist view there is none (the drawer is the page; at level 3 the rail IS the column).
  6. Frame objects are the real ones from `groupings` (the filename is the selection key and unique per collection), so
     `frameOf(path)` and flags keep working.
  This is the riskiest part: slice 2 starts with a **spike** that proves the synthetic stack through `drawerRender`, the preview
  and full view without touching `stackOf`, behind ui-smoke checks, before the View button goes in.

## 7. Slices (each landable, each useful)

1. **Mark and S.** Table + `v32`, the Op/command/fact/undo, `library_shortlist`, the state field, the key S (stack loses it), the mark
   on drawer figures/singles/preview/full view, the header meta count. JW can already shortlist while culling. Rust tests +
   ui-smoke.
2. **The Shortlist view.** The synthetic-stack spike, then the View button and the per-collection memory, the empty state.
3. **Preview rail and walking, the flag filter** in Shortlist view (header says when something is hidden), full view.
4. Right-click items, the palette word, the Claude tool, polish; docs (DECISIONS-TO-REVIEW).

## 8. Tests

Rust: toggle on/off, per collection (path scope: a sibling collection's photos are untouched), one undo step for a batch, redo, undo of a
photo that is gone is a conflict (like the flag tests in `history.rs`), survives a restack/reset to drafts, travels with a moved
photo, refused for a non-media path, the ladder/fresh-shape test. ui-smoke (the "color labels" section is the model): S toggles in the
grid (a stack = its frames), the drawer, preview, full view and Develop; typing S in a text field does nothing; the mark appears and
disappears on the `photo.shortlist.changed` fact; the View button switches; Shortlist view shows exactly the shortlisted photos with no
stack tiles; double-click opens the preview with the shortlist rail; next/prev stays inside it; the synthetic stack never reaches
`data.stackOf` (a check on the store); Dissolve/rename are absent; the flag filter applies. Contract check and `state-test` cases updated.

## 9. Questions for JW (one per line; the Tech Lead asks them one at a time)

- Q1. S used to open the selected stack from the keyboard. What should open a stack from the keyboard now (Space? Enter is Edit), or is double-click enough?
- Q2. The mark on a shortlisted photo: a small bookmark, a star (stars are the 1-5 scores, so I'd avoid it), or an "S" chip?
- Q3. ANSWERED (board 2468): no per-stack count; the bookmark mark in both views, behind one condition.
- Q4. Shortlist order: the collection's Sort (capture order by default). Do you want to drag them into a publishing order later (that is a separate todo)?
- Q5. Does the Shortlist view show rejected photos that are on the shortlist (the flag filter decides, default all), or should a reject take the photo off the shortlist?
- Q6. Should S in Develop shortlist the open photo, as P/X do flag it?
