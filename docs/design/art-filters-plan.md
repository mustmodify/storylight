# Art filters: how they are built (#1144, #1145, #1146)

The dev's plan, for the Code Reviewer and the Tech Lead. What the person gets is in the three todos; this is how.

## 1. How the edit holds a filter: a layer, composed where the edit is applied

`DevelopEdit` gets one JSON field with a default, as `auto` has: `art_filter: { id, strength }`. No schema change.

The stored sliders stay the photo's own corrections and are never written by a filter. `composed(edit)` returns the edit
with the filter's recipe on top, and `apply_edit` calls it first. Develop, export, tiles, thumbnails and the squares all
go through `apply_edit`, so they cannot disagree.

So, with nothing else to build: a second filter replaces the first; "No filter" removes the field and gives back exactly
what was there; a slider moved after a filter keeps working; Strength is one number.

How a recipe combines with the photo's own values (`s` = strength, 0..1):

| Control | Composed |
|---|---|
| Light, Temp, Tint, Vibrance, curve, mixer, clarity, texture, dehaze, grading lum | own + s × filter, clamped |
| Saturation | (1 + own)(1 + s × filter) − 1, so −100 is grey whatever the photo had |
| Grading wheels | hue and saturation added as vectors |
| Vignette | amounts add; midpoint, feather, roundness come from the filter when the photo has no vignette |
| Grading balance, blending | from the filter only when the photo has no grading |

## 2. What the rest does with it

| Where | What happens |
|---|---|
| Reset (all) | takes the filter off. Reset of one group leaves it |
| Copy / Paste settings | its own group, "Art filter", ticked by default |
| Copy vibe / Match look | the look is measured with the filter off; a vibe and a whole Match look carry the filter's id and strength, times the Strength applied |
| Apply vibe | a vibe with Light or Color replaces the photo's filter, also when the vibe has none. A light-only or colour-only match leaves it |
| Before / After | Before is without the filter |
| Strength 0 | stored as no filter |
| Auto, Auto Texture, look match readings | read the photo with the filter off, so they do not cancel it |
| Export | included (it goes through `apply_edit`) |
| Lightroom sidecar | writes the photo's own `crs` sliders only; the filter rides in `storylight:Params` |
| Undo, history | one step per Apply, "Art filter: Honey" (#1141 covers it) |
| "Changed" marks | a filter counts as an edit |

Commands: `develop.artfilter.list`, `develop.artfilter.run { paths, id | null, strength? }`, both for agents too. It only
writes the field, so any number of photos is one step with no decode and no task.

## 3. The squares

A new render message, `FilterTile { edit, long_edge, reply }`: in one message it swaps the params for the composed ones,
draws with `export_fit_rgb8` (#852) and puts the live params back (a guard, so a failed draw restores them too). The
caller asks for one square at a time, so slider and size messages run between squares, and closing the screen stops the
run. No offscreen engine, no second decode, nothing on the window or page thread. One log line a run: draws, first-square
ms, all ms.

Size: squares are about 370 CSS px on JW's window, cropped from the middle, so long edge 576 (short side 384 on 3:2).

**Not measured:** 24 draws at 576 on a UHD 630 against the 2 s budget, and drawing while the viewport is held hidden.
Slice 1 measures both on this PC; the UHD 630 figure can only come from JW's log. If 576 is too slow there, the squares
draw at 384 first and sharpen after.

## 4. Slices (they ship together)

1. The field, `composed`, the two commands, the readers in section 2 (#1144).
2. `FilterTile` and the run (#1144).
3. The ninth button and the screen (#1145).
4. The 23 recipes, the pair-difference and grey tests, the sheets for JW (#1146). The built-in vibes, `LookDelta`, the
   deltas file and its example go here, once nothing uses them.

## Rulings (Tech Lead, 12-23)

1. Sidecar: the photo's own `crs` sliders only. We write only a few of them, so Lightroom would show part of a filter, and
   a value back at 0 is not cleared, so a removed filter would leave traces. Test the `storylight:Params` round trip.
2. His own vibes stay, including any saved from a built-in's result. When the built-in list goes (slice 4), check that
   nothing stored names a built-in (settings, import options, history redo); what does must fail softly.
3. Recipes are frozen once shipped: the edit stores only an id. A changed recipe gets a new id and the old one stays,
   unlisted. A test pins the shipped numbers. An unknown id draws without a filter, keeps the field, and says so.
4. Black-and-white recipes: if the photo's own grading wheels can still tint the result, fade them by (1 − s). Test grey
   on a photo with strong Vibrance, mixer and grading of its own (slice 4).
