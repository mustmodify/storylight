# Compare: choosing the best frames of a stack side by side

**Status:** v0.3 draft (2026-09-12; 124 answered: Survey; JW's Lightroom Survey screenshot folded into §3.2 and §3.3), planner. JW's
requirement, open questions in §6 (asked one at a time). Not ready to build
until they are answered.

JW (2026-09-12): "We need to either always or sometimes use a 'compare' view
for images in a stack. Often I use a stack to say 'which one(s) are best' and
the way the comparison tool works in lightroom is perfect(ish). (I would like
to be able to long-click on an image to zoom in on all of them in the sameish
spot.) (What then happens with different orientations? IDK.)"

SPEC L-5.5 already lists "compare (2-up) + survey views"; neither is built.

## 1. In plain English

Open a stack and see its frames large, side by side, filling the screen,
instead of as a grid of tiles. Flag picks and rejects there with the usual
keys. Press and hold on one frame and every frame zooms to 100% at the
matching spot, so focus, eyes and expression can be compared directly; let
go and they all zoom back out.

## 2. What exists (read before building)

- **The stack drawer** (`ui/library.js`, `openLoupe` ~:2380, `.stack-loupe`):
  a resizable drawer over the grid with the frames as a `.frame-grid`, sort
  (Time / Rating / Flag), three tile sizes, P / X / U flags, arrow keys over a
  "current image" cursor (`loupeFrames`), multi-select, drag to make a pile
  (`pointerdown` on each figure ~:3147). Compare lives here, as a mode of the
  drawer, not as a new screen.
- **Pixels:** grid tiles come from `thumb://…?px=` (cached JPEGs, at most
  1024 px, `main.rs` `thumb_response`). The 100% loupe exists for Claude:
  `storylight_ingest::preview_crop_jpeg(path, cx, cy, size)` (MCP `crop_get`,
  #162) crops the camera's full-size embedded preview (45 MP on an R5) at a
  point given as fractions of the upright frame. Both show the **camera's
  embedded JPEG**, not Develop's render; Lightroom's Compare also shows its
  previews.
- **Faces:** each frame's analysis record has face boxes, eye state and face
  sharpness (`rubric/face.rs`); the ranking already knows the best frame
  (trophy).
- **Develop's viewport** is a native child window that shows one photo; the
  WebView cannot draw over it. Compare does not use it.

## 3. Design (draft; the parts that wait on JW are marked)

### 3.1 Entering and leaving

A **Compare** toggle in the drawer header (and a key, name and key for JW),
which swaps the tile grid for the compare layout; the same toggle or Esc
returns to the grid. [Q: always, sometimes, or remembered per stack; §6.]

### 3.2 Layout

All frames of the stack (or the selected ones, when two or more are
selected), each as large as the space allows. JW's reference is Lightroom's
Survey (his screenshot, 2026-09-12: ten portrait frames of Greenland Creek
Falls in two rows of five, filling the whole centre area, thin gaps, no
captions). So: pick the rows x columns that make the frames largest for this
count and their aspect ratios; frames of one orientation get equal cells;
mixed landscape and portrait frames share a row height and keep their own
aspect. Survey takes the drawer's full height (the drawer's "full" state). Each frame shows its flag, rating and the trophy. The
current-image cursor and P / X / U work exactly as in the grid; X dims a
rejected frame in place rather than removing it, so the layout does not jump.
**Survey, not 2-up** (JW, item 124: "it's the 'survey' view that I'm thinking
of"): every frame of the stack, or the selected ones when two or more are
selected.

Images: `thumb://` at the size the layout needs (up to 1024 px, the cache
limit) for the overview; above 1024 px the embedded preview through a new
`preview://` path that shares `preview_crop_jpeg`'s decode.

### 3.3 Press and hold to zoom all

- Hold the pointer on a frame for ~300 ms without moving (a move first is
  still the drag that makes a pile; a quick click still selects). Every frame
  shows a 100% crop centred on its matching point; moving while holding pans
  all of them together; releasing returns to the overview.
- **The matching point.** In the frame held, the point is where the pointer
  is. In the others:
  1. If the point is inside a face box, the matching point is the same spot
     in the corresponding face of each other frame (the face nearest the same
     place, matched by position and size), so the eyes line up even when the
     subject moved or the camera turned. This is the common case for people.
  2. Otherwise, register each frame to the held one with a **similarity
     transform** (shift, scale, rotation) fitted to matched image features on
     the overview images, and map the point through it. JW's screenshot shows
     why a plain shift is not enough: a stack holds the same waterfall at
     different focal lengths, angles and tilts. The HDR spike's alignment
     (`crates/pipeline/examples/hdr_spike.rs`) is shift-only and suits
     tripod brackets, not this. The feature matcher (a crate or our own) is
     the builder's choice, measured: time per pair on 1024 px images, and
     the share of the screenshot's kind of stack it registers. Registration
     also answers orientation: a portrait and a landscape frame of the same
     scene register with a rotation, so JW's "what happens with different
     orientations" is handled whenever the frames overlap.
  3. A frame that does not register (too little overlap, or a different
     scene) falls back to the same point as fractions of its upright frame,
     and a point that maps outside a frame shows that frame's nearest edge.
     Either way the frame carries a small note ("not matched"), so a
     mismatched zoom is never mistaken for a matched one.
- Speed: a crop needs the frame's full embedded preview decoded (about
  200 ms per 45 MP frame, measured for Develop's preview, #128). For a stack
  of N frames, decode all N previews when Compare opens, in the background,
  nearest the cursor first, and keep them only while Compare is open, within
  the wanted list's memory budget (#533). Measure first: decode time per
  frame, memory per decoded preview, and how many fit.

### 3.4 What stays out

No Develop edits in Compare (the camera's preview, as in Lightroom); no new
flagging model; no change to the grid view.

## 4. Files

`ui/library.js` (drawer mode, layout, hold-to-zoom), `ui/*.css` (layout),
`app/src-tauri/src/main.rs` (`preview://` crop path beside `thumb://`),
`crates/ingest/src/lib.rs` (`preview_crop_jpeg` sharing a decoded preview),
the wanted list (`crates/pipeline` decodes) for the background preview
decodes, ui-smoke tests.

## 5. Tests (fail first)

To be written once §6 is answered: toggle in and out keeps the cursor and the
selection; P / X / U in Compare flag the cursor frame; hold 300 ms zooms all,
a move first starts a drag instead; release restores; a face-matched point
lands inside the corresponding face box in every frame of a fixture stack;
different orientation without a face shows the centre and the note.

## 6. Questions for JW (one at a time, numbered by the Code Reviewer)

1. (124, answered) Survey: all frames side by side, not Lightroom's 2-up
   Compare.
2. (125) Compare always when a stack opens, a toggle, or remembered per stack?
3. (126) Matching point: face-first, as in §3.3, acceptable?
4. (127) Names: the mode's name ("Compare"?) and its key.
