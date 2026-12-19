# HDR merge — bracket grouping, the merge screen, and the engine

**Status:** Draft v0.1 (2026-09-05). Owner: JW. This is the brief for the dev
agent(s). It records what JW decided in conversation, what is already built,
and the work still to do, in phases that each end in something JW can see. Where
JW has not decided, it says so under "Open questions" instead of guessing.

**Implementers: the work order is @docs/design/hdr-merge-plan.md** (v1,
2026-09-05). It carries JW's later decisions (undo removes the whole merge;
Refine splits into 5 or fewer; Include has a guaranteed floor; rawler 0.8
first) and wins where the two disagree.

Companion to @docs/SPEC.md section 8 (the long-term HDR requirements H-0 to
H-11; this document is the first slice of them and does not replace them) and
@docs/slcli.md "Bracket detection" (the rules the detector was ported from).
Work in a worktree, claim your todo, take the build lease (@CONTRIBUTING.md
sections 1 and 2).

## 1. The ask

JW shoots HDR brackets: almost always three raws, a Canon R5, with the camera
also writing its own HDR JPG per set (and sometimes a merged `-HDR.dng`). Today
the app does not know a bracket is one picture. He wants to:

1. see a bracket as **one picture** in the Library, not three or four near
   duplicates in a stack;
2. **merge** a bracket from the app, with an interface that starts as one click
   and discloses control in steps, down to "don't use the third frame in this
   zone";
3. keep the UI usable: **one screen that fits the window with no page scroll**.

## 2. Decisions (JW)

Everything here is decided unless it says otherwise.

**Merge inputs.** Only a bracket's raws feed a merge: the `Base` and `Wing`
frames. The camera's JPG and Photoshop or TIFF files are `Result` frames:
already finished pictures, never merged again.

**Files Storylight cannot read are pretended away.** Lightroom's merged
`-HDR.dng` / `-Pano.dng` cannot be decoded (rawler 0.8 reads their header and
256 px thumbnail but fails on the JPEG XL half-float pixels Lightroom 14 and
later writes), so they are role `Ignored`: in no bracket, counted in no
bracket's size, hidden in the stack view, never a stack's cover. When the
decoder can read them they become ordinary `Result` frames; the one rule to
remove is `is_unreadable_output` in brackets.rs. (JW, 2026-09-05: "unless you
can read those images, storylight should pretend those don't exist.") Not done
yet: the photo counts on stacks and collections still include them, and
grouping still sees the files. The code says so in one place,
`BracketTag::mergeable()`
([brackets.rs](../../crates/library/src/brackets.rs)). Use it; do not
re-derive it from file extensions. (JW: "obviously when merging the HDR, we
should not try to merge the jpg or photoshop file.")

**A stack's face is the mid-exposure frame.** Not the underexposed wing, and not
whichever frame ranks best.

**Layout: sources on the left.** The merge screen has the three source previews
in a column on the left, the combined image beside it, and the contextual
sidebar on the right. JW's prototype measured both layouts at 1600x900 with
previews at least 220 px wide: sources-on-left gave the main image 929x620
(40% of the window), sources-on-top 612x408 (17%). Wide windows have spare
width and scarce height; a row of previews spends the scarce one. The prototype
still has the toggle; the real screen needs only the left layout, but it should
degrade sensibly in a tall or narrow window (see 4.1).

**Three tabs are three levels of control.**

| Tab | Question it answers | Default view |
|---|---|---|
| Automatic | "Here is the merge. Press Merge unless something looks wrong." | Photo, Problems overlay available |
| Eligibility | "Which exposures may be used where?" | Mosaic |
| Contribution | "How much does each allowed exposure contribute?" | Mosaic |

**Views are independent of tabs.** Photo (just the merged image), Mosaic (the
region structure), Problems (conflict, uncertainty, blur and clipping warnings),
Compare (before and after). Mosaic and Problems are overlays; Compare is a
comparison mode.

**Include / Exclude / Auto, per exposure per tile or zone.** (JW, 2026-09-05.)

- **Include** means "may be used here". It is **not** forced to 100%.
- **Exclude** means "not used here".
- **Auto** is the engine's own decision.
- On the Eligibility tab the weights are **automatic**: the user decides what is
  allowed, not how much. An included exposure that automatic weighting would have
  given 0 gets a modest automatic share alongside the others.
- Manual weights exist only on the Contribution tab, are optional, and
  Include/Exclude work without them.
- At least one exposure must stay usable in every region: the last one cannot be
  excluded. Including an exposure the engine judged bad (ghosting, clipped)
  should warn.

**Source thumbnails act as filters.** On Eligibility, clicking Dark, Medium or
Bright highlights the regions where that exposure is *eligible* and dims the
rest. On Contribution it means where it *contributes*. Keep the words exact:
"eligible" and "contributes" are different questions.

**Tiles are not squares.** The prototype's grid squares are a demo shortcut.
Real regions follow edges in the image (superpixel-style), because a straight
tile edge through trees against sky leaves a visible seam when a frame is
excluded on one side. See 5.3.

**Entry point.** "Merge HDR..." on a bracket in the open stack, next to its
`HDR` badge. Not a new top-level module.

**Output.** Engine 1 of SPEC section 8.2: a linear float DNG that flows through
the normal Develop pipeline, auto-stacked with its sources (H-7). The preview
is a fast, lower-resolution merge; the saved file is full resolution.

## 3. What exists today

All of this is in the main checkout, **uncommitted** as of this writing (see
section 9).

| Piece | Where | Notes |
|---|---|---|
| Bracket detection | [brackets.rs](../../crates/library/src/brackets.rs) | Pure: `detect(shots, window, min_span)` returns a map from filename to `BracketTag { id, role, size }`. Roles `Base`, `Wing`, `Result`, `Ignored`. Rules from slcli: frames at most 2 s apart, a run of 2 to 9, at least two raws spanning at least 1 stop of metered EV (at ISO 100, `rawcheck::ev100`). A derived name (`-hdr`, `-pano`, `-edit`) with a `.dng` extension is `Ignored` (unreadable); with a readable extension it is a `Result`. 8 tests, using the real R5 pattern. |
| Bracket command | `library_brackets` in [library_cmds.rs](../../app/src-tauri/src/library_cmds.rs) | Reads the catalog's stored EXIF (`analysis_under`), direct children of the folder only, returns tags keyed by canonical path like `library_dims`. A photo the EXIF pass has not reached is in no bracket yet. |
| Stack drawer | [library.js](../../ui/library.js): `bracketMap`, `loadBrackets`, `drawerFrames`, `bracketBadge` | A bracket shows as its base frame with an `HDR 3+1` badge (top centre). The badge toggles the other frames. Flagging a bracket flags all its frames (`withBracketMates`). |
| Stack cover | `stackSheets` in library.js | The cover is the bracket's base, never a wing. |
| Display-time fusion | `fuseBrackets` in library.js | Draft stacks that share a bracket are merged for display. **A stopgap, and a harmful one**: nothing is saved, hand-made stacks are skipped, and stored stacks still hold the split underneath. Measured 2026-09-05 on "Juniper Picnic 91, 2026" (a scan with the current clustering, brackets approximated by filename sets of four): clustering alone gives 41 stacks of at most 12, but every one of the 40 sets is spread across 3 or 4 stacks, because the dark, normal and bright exposures look different and cluster with their own kind. Fusing stacks that share a set then chains them into **3 stacks of 4, 20 and 137 frames**, which defeats the cap. Phase 1 replaces it; until then consider turning it off. |
| No cluster cap | `DRIFT_REACH = 2` in [lib.rs](../../crates/library/src/lib.rs) | A stack has no ceiling on its pictures (a bracket is one) since #1026 (JW 2026-11-29); a slow drift is kept from chaining by the centroid bounds: the neighbour way in needs the run's centroid within 2 x `max_distance`, and pass 2 joins by the whole group's centroid. The cap was 12 before #580 and 8 until #1026. |
| Prototype | `%USERPROFILE%\Downloads\hdr_merge_layout_demo.html` | Single-file demo with real photos embedded. Copy it into the repo if you want it versioned; it is not there yet. Also `hdr_merge_simulator.html` (the original, top layout, not height-fitted). |

## 4. The merge screen

### 4.1 Layout and fitting

- The screen is exactly the window: `height: 100dvh`, no page scroll, every flex
  or grid child `min-height: 0`. Only individual panels scroll inside
  themselves (the sidebar).
- **Images are sized by the box they sit in, not by their width.** The prototype
  does this with a `.fit` container (`container-type: size`) and
  `width: min(100cqw, 100cqh * aspect)` on the picture, so tiles and overlays
  stay registered with the image when it is letterboxed. Reuse that idea; do not
  go back to `width: 100%; aspect-ratio`, which is what made the first prototype
  150vh tall.
- Sources column: three previews stacked, each at least a readable minimum
  width (JW's slider default: 220 px). Everything else goes to the main image.
- **A "Hide sources" control** gives the main image the whole column; use it by
  default once the user starts editing.
- Sidebar: its own internal scroll; the Merge/Save buttons stay pinned.
- Narrow or tall windows: move the sources into a row above the image, or the
  sidebar below it. Do not let the page grow.
- Support **N exposures** (3 typical, 5 and 7 exist). Name each by its EV
  offset, not "Dark/Medium/Bright"; the column scrolls or compacts if N is large.

### 4.2 Automatic tab

Calm. Top: the sources. Main: the combined image, default view Photo, Problems
overlay optional. No mosaic, no big legend. Clicking a problem region shows that
region's details only (issue, confidence, which exposures, a recommendation
that points at Eligibility). Clicking a normal area shows nothing or something
very light. Controls: view Photo/Problems/Compare, Merge, and a way to go to the
next tab.

### 4.3 Eligibility tab

The mosaic is on. Regions are coloured by their eligibility combination; keep
only a tiny legend (the three exposures, Problem, Uncertain) and put the
explanation in the sidebar on selection.

Sidebar on selecting a region: id, area, status, a clean zoomed crop (no tiles),
the **reason** each exposure is or is not eligible ("Bright: 12% clipped",
"Medium: motion against the reference"), the Include/Exclude/Auto control per
exposure, and the **automatic** weights chart (read-only here). A problem
region offers one-click **"Use <reference> only"**, the most common ghost fix.

Editing at scale matters: the prototype shows thousands of tiles and nobody
edits those one by one. Provide at least: marquee select (the app already has a
rubber-band selection), **select by condition** ("everywhere Bright is clipped",
"every ghosting region"), and later a brush or lasso. SPEC H-5b is the long-term
version of this.

### 4.4 Contribution tab

Same picture, plus the sidebar becomes the action panel: current weights, the
Include/Exclude/Auto controls, optional manual weights, "reset this region",
"reset all". The weights chart should say what it is: **typical** per-region
weights; the engine's real weights vary per pixel.

### 4.5 Compare

Compare is the draft against a baseline. Candidates, JW to rank: the automatic
merge before the user's edits; the reference frame alone; **the camera's own HDR
JPG**, which every R5 set already has and is a useful "what Canon did" baseline.
The prototype's Baseline/Draft switch is the first of these; decide whether the
others are wanted.

### 4.6 Recipe, undo, persistence

A merge is non-destructive. Store a **merge recipe** per bracket (the reference
frame, alignment choice, per-region Include/Exclude/Auto, optional manual
weights) alongside Develop edits, so the user can leave and return, and route
every change through the existing mutation and undo history
(@docs/design/mutations-refactor.md, @docs/design/messaging.md). Regions must
have **stable ids** so overrides survive a re-run, and the saved overrides must
survive the preview-to-full-resolution scale (record region membership, not
preview pixel positions).

Ruling (Tech Lead, 2026-10-11): the region tabs (Eligibility, Contribution) edit
the saved merge; the preview is for looking only. The mosaic is built from the
full merge and kept under the merge's id, so undo, render and the stale-file
report all work on it as they do. The preview has no merge id and no mosaic (a
second, unrecorded merge lifecycle whose regions would be cut from a quarter of
the pixels). Before a merge the two tabs open on one line, "Merge HDR first, then
choose which exposures to use where.", with the Merge HDR button. Revisit only if
the owner finds merge-first in the way; the later option is a mosaic keyed by the
bracket and built from the preview, not a preview merge id.

## 5. The engine

### 5.1 Inputs and alignment

Inputs are the bracket's mergeable raws only (`mergeable()`). Alignment is
translation first (SPEC H-3 median-threshold-bitmap), with affine and
homography later; handheld brackets move slightly and every overlap map depends
on this. If alignment fails, say so and offer to merge unaligned or choose a
reference; do not silently produce a ghosted result.

### 5.2 Eligibility rules

A frame is ineligible in a region for explicit, inspectable reasons, each with a
threshold the developer documents:

- **Clipped:** blown highlights or crushed shadows. The app already measures
  blown area per frame (`blown.rs`, `rawcheck.rs`); reuse it.
- **Noise floor:** underexposed enough that the signal is below the noise.
- **Motion:** disagreement with the reference frame after alignment and
  exposure matching (this is new work).
- **Blur or mismatch:** detail that differs between frames.

The sidebar's "why" strings come from these rules. A black-box eligibility is a
defect.

### 5.3 Regions (zones)

One segmentation of the **aligned** stack, shared by all exposures, with
boundaries that follow image edges. Neighbouring regions with the same
eligibility combination are grouped into **zones**; "don't use the third image
for this zone" is a zone operation. The scene segmenter in `crates/vision`
(`segment.rs`, ADE20K groups such as sky) is a candidate input for semantic
zones, but whether zones are exposure-based, semantic or layered is open (see
section 8).

The merge must **blend smoothly across region borders** (a pyramid or feathered
masks), so a rule change at a border does not show as a seam. This is the
largest quality risk in the project and is merge quality, not UI.

### 5.4 Weighting and output

Noise-optimal per-pixel weights within the allowed set (SPEC H-4), clipping-aware
highlight fill (H-6), and output as a float DNG (H-7), full EXIF carried over,
auto-stacked with its sources. The preview path must be fast enough to update
as the user changes a region (a lower-resolution merge); the full-resolution
merge runs once on Save.

### 5.5 Resources

Background work follows the project's rules: a merge or analysis pass yields to
the user's own actions and does not take over the machine (the existing chore
pools run at lowest priority and wait for grouping scans; follow that pattern,
and CONTRIBUTING principles 2 and 4).

## 6. Phases and acceptance

Each phase ends in something JW can see. Do them in order unless noted.

**Phase 1: bracket-aware grouping.** Replaces the display-time stopgap.
- Detect brackets **before** stacking, so a bracket can never split across
  stacks, including stored stacks and the live partial snapshots during a scan.
  Detection needs the EXIF capture time (not the file mtime: the camera's JPG is
  written seconds after its raws) and the metered EV, which a fresh scan does not
  have yet. Decide where that comes from (read it during fingerprinting, or have
  the scan wait for the EXIF pass); this is the real design question of the phase.
- Cluster brackets as **units**: a bracket's signature is its base frame's, and
  a stack counts brackets, not files (there is no cap since #1026).
- Show the bracket on the collection's **stack tile** too (the badge exists only
  in the open stack today).
- Remove `fuseBrackets` once the data is right. Existing saved stacks that split a
  bracket need a one-time, explained repair or a clear decision to leave them.
- Accept: on "Juniper Picnic 91, 2026" no bracket spans two stacks, covers are
  mid-exposure frames, the first-ever open (before any EXIF pass) still groups
  correctly, and a unit test covers a bracket straddling a similarity boundary.

**Phase 2: merge screen shell.** "Merge HDR..." on a bracket opens the screen
(section 4) with the real frames, the three tabs, sources left, fitting one
window at 1600x900, 1280x720 and a tall window. No merge yet. Accept: no page
scroll at those sizes; only mergeable raws appear as sources. **Built
2026-09-13 (Dev-3, #588 4a)**: `ui/hdr.js`, the view `hdr`, the layout of
`prototypes/hdr_merge_layout_demo.html` (copied here); the sources are named by
their EV offset from the Base (`BracketTag.ev`).

**Phase 3: engine spike.** Align the raws and produce an automatic merge preview
for one bracket; compare it with the camera's HDR JPG and write down what is
visibly better or worse. Time-box it and report. This decides whether Phases 4
and 5 are feasible as designed.

**Phase 4: regions and eligibility.** Section 5.2 and 5.3, the Eligibility tab
(4.3), with reasons shown. Accept: regions follow edges; trees against sky show
no seam when a frame is excluded on one side; eligibility reasons are readable.

**Phase 5: contribution, overrides, recipe.** Section 4.4 and 4.6. Accept: undo
works, a recipe survives closing the screen, and overrides survive a
full-resolution re-render.

**Phase 6: output.** Float DNG, EXIF, auto-stack with sources (5.4). Accept: the
saved DNG opens in Develop and in a second raw tool.

## 7. Known rough edges in what is built

- Bracket data arrives a moment after a collection opens; covers and badges can
  change once as it loads.
- `bracketMates` reads `openLoupeG`, which can be stale right after a drag between
  stacks.
- Fusion chains stacks together (see the measurement in section 3): on a fully
  bracketed shoot it can produce one very large stack.
- Fusion skips hand-made stacks, so a bracket split between a hand-made stack and a
  draft stays split.
- The stack-view code review (a separate list of findings: M/L sizes equal S for
  small stacks, resize bar while full-height saves a hidden height) is still
  open.

## 8. Open questions for JW

1. **Zones:** exposure-based (blown, crushed), semantic (sky, ground, subject),
   or both layered? How does a user pick one: click a region, pick from a list,
   paint a mask, edit an edge?
2. **Alignment:** do we align frames ourselves, or assume a tripod?
3. **Reference frame:** the mockup says "based on Medium"; the user should be
   able to choose it. Is Medium (the base) the right default?
4. **Include on a frame the engine judged bad:** warn, or block?
5. **Compare baselines:** merge-before-edits, reference frame, the camera's JPG,
   or all three?
6. **First build:** Automatic tab only, then the other two?
7. **The camera's HDR JPG as a cover or best frame:** the code treats the middle
   raw as the cover and the JPG as a member. JW may prefer the opposite.

## 9. Housekeeping

- The bracket, sort, size-picker, click-to-select and cluster-cap work described
  in section 3 was done directly in the main checkout and is **uncommitted**.
  CONTRIBUTING section 1 says changes go on a `wt/` branch in a worktree. Move it
  onto a branch (or commit it) before starting Phase 1, so the next agent does not
  build on a dirty main.
- Nothing here has been run against a real collection by anyone but the author
  in a short session; treat the "works" claims in section 3 as untested until
  Phase 1's acceptance run.
