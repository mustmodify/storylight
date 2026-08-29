# Sharpness map — where a frame is sharp, and how sharp

Status: **step 1 in progress** (2026-08-29): the measure and sample images, in
`crates/library/src/sharpness_map.rs`. TODO #164. Called the focus map until
JW renamed it (2026-08-29): it measures sharpness, and soft can be missed
focus, motion or shake.

A per-frame map of which parts of the image are sharp, shown as a coloured
overlay in Develop, in a pile (the drawer) and on the collection grid, plus
summary numbers that feed rating and assisted culling. It is the per-region
version of the sharpness score that exists today
(`assess_sharpness`, @crates/library/src/lib.rs), which already computes a
sharpness value for every pixel of the preview and then keeps only a 6×4 grid
and two numbers.

Decisions are marked **(JW)** when JW made them, and **(proposed)** when they
are an AI recommendation he has not yet ruled on, per
@docs/design/task-system.md §12.

---

## 1. What the overlay shows

Three shades of one colour, a blink and nothing:

| Shade | Meaning | Measured against |
|---|---|---|
| Darkest | Absolutely tack sharp | a **fixed** threshold, the same for every frame |
| Middle | Really, really sharp | **relative** to this frame's own sharpest area |
| Lightest | Quite good | **relative**, further below the frame's peak |
| Blinking | Can't tell | too little detail to judge (**null**) |
| Nothing | Soft | — |

- **Three shades give both a fixed and a relative reading (JW).** An area that
  meets the fixed bar is darkest regardless of its relative rank. A frame that is
  soft everywhere still shows where focus *landed* in the lighter shades, while
  the darkest shade never appears. "Focus is on her ear and nothing is truly
  sharp" is readable at a glance.
- **Can't tell is null, never soft (JW).** Sky, fog and smooth walls carry no
  detail to measure. Painting them "soft" is the false-F failure of #69 (Craggy
  Sunset: 7 F + 1 C on frames that look fine). Null is its own state, and it is
  the one that blinks.
- **Configurable (JW):** whether null blinks (or uses another colour instead),
  the colour, and a change of colour when the photo already contains it.
  (proposed) The three shades are one hue at three strengths, so the
  colour-avoidance check only picks a hue. It needs a coarse hue histogram,
  which is cheap to record in the same pass; `ImageStats` has only mean R/G/B
  today.
- (proposed) Null blinks slowly and at low contrast by default. In a fog or
  sunset frame most of the picture is null, and a hard blink over most of a
  photo reads as an alarm. **JW: blinking null is fine; adjusting for fog comes
  later, perhaps using context awareness** (knowing the scene is fog or sky).
- (proposed) The two relative cut-offs start as settings, to be tuned by eye on
  real shoots. Choosing them is a matter of taste.

## 2. The data

- **Store raw sharpness values, not shades (proposed).** The map holds the
  measured value per cell. Shading is applied when it is drawn, so the fixed
  threshold, the relative cut-offs and any recalibration (#69) are settings
  changes, not recomputation.
- **Null comes from a detail check** (proposed): a cell whose local contrast is
  below a floor is null, whatever its sharpness value says.
- **Grid size:** around 64×43 cells on the preview, about 2.7 KB per frame
  (proposed; to be checked by eye against real masks).
- **Summary numbers per frame**, for rating and culling: % of the *textured*
  area that is tack sharp, % at each shade, and whether the sharp area sits under
  the camera's **AF point** (Canon writes it in the maker notes) and, once #80
  lands, on a **face**. "Sharp background, soft face" is a missed shot that a
  plain percentage would rate highly. That is the signal `rank_stack` lacked
  in the #52 run, where it disagreed with JW's eye in 4 of 5 piles.

### 2a. The measure (2026-08-29, after the first sample images)

The first version kept the whole-frame measure per cell (variance of the
Laplacian on a 1000 x 1000 squeeze) and called a cell "can't tell" below a
fixed luma spread of 6. On ten real frames: smooth skin was can't-tell (a face
is what most needs judging), a hazy sunset was 88% can't-tell, and no cell of
any frame reached tack sharp. Variance of the Laplacian grows with the square
of contrast, so a crisp but faint edge read as soft. Replaced (proposed):

- **Measured at 4096 px on the long side, aspect kept**, in stored
  orientation. At 1000 px "sharp" and "tack sharp" can't be told apart.
- **Can it be judged:** at least 1% of the cell's pixels are edges stronger
  than 4x the frame's own noise (Immerkær's estimator, from the frame's
  flattest cells), with fewer than 20% blown out; edge pixels touching a blown
  one don't count.
- **How sharp (steepness):** per edge pixel, the largest step to a neighbour
  over twice the 9 x 9 local standard deviation; per cell, the 90th
  percentile. About 1 for a crisp edge, falling as blur spreads it; contrast
  cancels.
- Shades: tack at steepness >= 0.6 (fixed), sharp >= 0.75 of the frame's peak,
  good >= 0.5 of it. Starting values, to be set by eye.

### 2b. Names: Map, Mask, Raster (JW, 2026-08-29)

- **A Map is a measurement** (`SharpnessMap`, later blown or noise maps): it
  can be shown, never edited through.
- **A Mask is an edit selection** (gradient, colour range, subject): shown and
  applied.
- **Both hand over a `Raster`** (`crates/library/src/raster.rs`): one 8-bit
  channel over the frame in its stored orientation, the space Develop's
  working image is in. One overlay path draws any of them: a texture in
  Develop's shader (the viewport is a native window above the page, so CSS
  can't draw there; TODO #147(b)), a CSS `mask-image` everywhere else.

## 3. When it is computed

- **Masks are computed on demand (JW: "30 AT MOST, usually more like 10").**
  Measured 2026-08-23 (`crates/library/examples/analysis_bench.rs`, release
  build, CR3s from one shoot): decoding a frame's embedded preview alone takes
  ~0.45 s, and sharpness on top of it ~0.54 s in all. The ~50 ms figure this
  section first used came from an old code comment and was about 10× low. So
  10 frames is ~5 s of CPU and 30 is ~16 s, divided across the index pool's
  threads. Worth a progress indication, and worth reusing the preview decode
  the analysis records already pay for. Finished maps go in a file cache next to
  the per-frame analysis records (`crates/library/src/analysis.rs`). That means
  no schema change, and nothing to undo if the design changes.
- **Sharpness someone is waiting for comes before chores; the passive scan is
  a chore (JW).** An on-demand mask is an action, so it must not queue behind
  the grouping scan or the background sharpness pass (README, the four
  principles).
- **Drop maps nobody has viewed in two months (JW).** They are quick to
  recompute. That means the cache records last *viewed*, not last written.
- **Summary numbers are computed for every frame** during the existing
  sharpness pass (proposed). Rating and culling need them for every frame in a
  pile, and that pass already has the pixels in memory.
- **Develop:** the cached map appears instantly. Later, a live GPU pass over the
  full-resolution demosaiced image can replace it; on data already on the card
  that costs well under a millisecond.

## 4. Source: the preview first, the raw when the machine is idle

- **Start from the camera's embedded preview (JW).** It is fast and good
  enough to begin with.
- **Upgrade from the raw opportunistically (JW):** when the health score is
  above a high bar (**3.2 proposed by JW**, a B+), compute sharpness and other
  analysis from the raw for frames in **recently viewed** and **recently
  imported** collections. Still noise-compensated (§5).

How that fits the machinery (proposed):

- **It is a new tier below chores.** It runs only above the bar and never
  forces its way through. Call it **idle work**. (Ordinary chores never force
  their way through either since 2026-08-23: `gate()` in
  @app/src-tauri/src/tasks.rs holds a chore at red with no time limit, per JW.
  See TODO #46.)
- **The bar is a score, not a band.** 3.2 sits inside green (2.5–3.5), and
  the gate works in bands today, so idle work needs a numeric check.
- **Hysteresis:** start above 3.2, stop below about 2.8. The upgrade loads the
  machine itself (the score measures our own CPU too), so a single threshold
  would flap on and off. That is the unbuilt AIMD controller's job (#46); a
  start/stop pair is enough until it exists.
- **Granularity: one frame per admission.** The check happens between frames,
  which gives the pause-for-an-action behaviour the principles require without
  the general pausable-chore machinery.
- **Memory bounds concurrency:** a full R5 Bayer plane is about 93 MB (#47(d)),
  so one or two raw decodes at a time, not the whole pool. Disk counts as a
  neighbour too: each CR3 is about 45 MB to read.
- **Order:** the open collection first, then recently viewed, then recently
  imported.
- **Every result records its source** (`preview` or `raw`) and an algorithm
  version. A raw result supersedes the preview one. This is the
  content-plus-algorithm cache key that #50 asks for.
- **The two sources need separate calibrations.** The preview is gamma-encoded,
  sharpened and noise-reduced in camera; the raw is none of those. The fixed
  "tack sharp" threshold fitted on previews will not transfer. Each source needs
  its own thresholds, fitted against the same hand-labelled frames.
- Open: other analysis worth upgrading the same way, such as true highlight
  clipping from the raw rather than the preview's clipped 8-bit rendering.

## 5. ISO and noise

- **Record ISO and compensate where feasible, by camera if possible (JW).**
  ISO and the camera model are already stored per frame by the EXIF pass
  (`ingest::capture`, which also drives the `low-light` tag).
- **Proposed method: measure each frame's noise from its own flat areas and
  subtract it** rather than look it up in an ISO-by-camera table. For even
  noise, the sharpness measure in use (variance of a 4-neighbour Laplacian)
  rises by a fixed multiple of the noise variance (20σ²), so an estimate of σ
  from low-detail regions gives a direct correction. Why not a table first:
  - the preview has been through the camera's own noise reduction, set by
    in-camera options as well as ISO, so a raw-ISO table would not match it;
  - it works for any camera with no calibration data;
  - raw-sourced results (§4) have no in-camera noise reduction, which makes the
    correction matter more there, and an in-frame estimate covers both sources.
- **A table remains the fallback** if in-frame estimates prove unreliable.
  Calibrate it on JW's own R5: one scene at ISO 100 / 800 / 3200 / 12800.

## 6. Analysis resolution

At 1000 px "tack sharp" means "not visibly soft at screen size", not "sharp at
100%". Moving the analysis to ~2000 px roughly quadruples the arithmetic but not
the decode. Measure on a real R5 file before choosing. The raw upgrade (§4)
makes full resolution available anyway.

## 6a. Where it shows and how it is drawn

- **Screens (JW, 2026-08-29):** the collection grid, the pile (stack)
  drawer, Develop, and the **Analysis** screen (the fifth main menu item:
  Welcome, Import, Library, Develop, Analysis), where clicking the sharpness
  measurement shows the map. **`S` toggles it on any screen that can show it**,
  bound through the keymap (Settings, catalog meta `keymap`). The button is
  **Show Sharpness**. A checkbox for it is open; JW wants to discuss where.
- **Blown out is can't-tell too (JW).** A cell where enough of the preview is
  clipped blinks like a flat one: a blown highlight against a dark edge reads
  as strong detail and would otherwise paint as tack sharp. (proposed) The
  test is the share of the cell's pixels at or above luma 251 (`clip_high`'s line) in the preview; true
  clipping from the raw is the §4 upgrade.
- **Drawn as two mask images per frame (JW chose by blind test, 2026-08-29).**
  The map becomes two 64×42 alpha images: one for the shades (opacity is the
  strength), one for can't-tell. Each is an element over the thumbnail with
  that image as its CSS `mask-image` and `background: var(--focus-hue)`. The
  colour is one CSS variable, so recolouring every map, or one frame whose
  photo already contains the hue, redraws nothing; the blink is one shared
  opacity animation on the can't-tell layer.
  - Measured (synthetic maps, Chrome 152, main-thread build time): SVG with
    one rectangle per run of equal shades needs ~340 rectangles per map and
    ~0.74 ms per tile; a canvas ~0.13 ms; the mask image ~0.18 ms. A ~33-tile
    screen costs ~25 / ~4 / ~6 ms. JW then scrolled 700 tiles of each, blind:
    SVG was the slow one to redraw after a fast scroll and during a brisk
    one; canvas and mask could not be told apart. Mask won on colour.
  - Overlays are built for tiles near the screen, not for the whole grid.
  - **Peak and shading are computed in Rust** with the map and sent ready to
    draw: in the browser the shading (mostly the sort for the peak) cost
    ~0.5 ms per tile, more than drawing.
  - Reverse: if per-photo recolouring is dropped, canvas is equally good.

## 7. First step

Before any UI: extend the sharpness pass to emit the grid and render masks
for one real pile, one portrait and one sunset as images to look at. If the
map doesn't read right on those, nothing built on top of it will.

## Open questions (JW's)

- Where the summary numbers live once sorting or filtering by them is wanted:
  catalog rows (a schema step that competes with #131/#152 for v14) or the cache.
- The two relative cut-offs (tune by eye).
- Whether 3.2 is the right bar once the idle tier runs on a loaded machine.
