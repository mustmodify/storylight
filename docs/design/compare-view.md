# Winnow: choosing the best frames of a stack side by side

**Status: slice 1 built (ui/winnow.js, 2026-09-13: pages, layout, the W toggle, pass 2, remembered per stack); slice 2 (press-and-hold zoom, `preview://`) and the palette command are not.** Ready to build. v1.1 (2026-09-13: 127 answered, the key is W; 126 answered, pass 2 un-picks; 2026-09-12; answered: all frames side by side (124), pages of 8 and a second pass over the picks, a toggle remembered per stack (125), the name **Winnow** with `/winnow` and `/survey` as an alias (128); stacks are near-duplicates, JW, so the matching point is a small registration), planner. JW's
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
  "current image" cursor (`loupeFrames`), multi-select, drag to make a stack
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

### 3.0 winnow-view: a screen now (JW, 2026-10-11, #751)

Winnow is a whole-window screen, **winnow-view**, like full-view; the drawer-mode layout below (3.1, 3.2) is what it replaced where the two
differ. JW, with a screenshot of the stack view and one of Lightroom's Survey: "Here's what I want from winnow. From this screen, (a) winnow is
a button not a checkbox. (b) when I click on it, I go to winnow-view which looks a the biggest pane here (just the images in the stack) but all
images in the stack, again up to 8 at a time, are stretched to max size on the screen; other parts of the window (the stacks, titlebar) go
away. Here's what lightroom does. I see you copied the grey box bit. NO! That's not the cool part of what it's doing. The cool part is that
it's saying "ok let's _just_ focus on these images. Pick these then go to the next page of images."" Then: "no bands at all, if I understand
what a band is. That grey box from lightroom does not serve our purposes. We just want to view the images max size available." And: "We do
want to see a total number of images, number picked/rejected/unflagged, and the page we're on, total pages, etc." And: "I'd be interested in a
temporary toggle to use the same "view" as we have now of images (ie just the image, name, flags, etc) as opposed to whatever the dev comes up
with. Might be useful to keep the meta-data."

What it is: the stack's Utilities menu has Winnow as a plain action (not a checked row), and W does the same, at level 2 and level 3. While
it is open the app's header and banners, the stack column, the stack's header and preview-view are hidden (`body.winnow-view`) and the drawer's
own figures fill the window, so flags, selection, the cursor, trophies, undo and the press-and-hold zoom (3.3) are the same code as before.
Pages are at most 8 (3.2a), each laid out as rows that share a height, every photo in its own shape, as large as the window allows, with only a
gap of 8 px between photos and at the window's edges: no cell, no box, no grey, no name line. The filename and the trophy show faintly over a photo on
hover; the flag is the photo's own outline (#719). Esc, the close button or W returns to where it was opened (level 2 or level 3), same stack
and photo. It is not remembered per stack: a stack opens as the stack view.

Overlays that take no room: the counts line at the top left ("Into The Orchard › 8:25pm · 23 photos · 5 picked · 2 rejected · 16 unflagged ·
page 2 of 3"; in the second pass "the picks: 5 · page 1 of 1"), always shown; at the top right the **Details** toggle, "Winnow the picks (N)" /
"All photos" and a close; at the bottom right the page arrows. The controls fade out when the pointer has been still for 2 s and come back
on a move; the counts line stays.

**Details is TEMPORARY** (JW's ask): off (the default) draws bare photos; on draws the stack view's tiles (the same figures with the name line,
flag mark, trophy and badges), laid out the same way, as large as fits. It keeps the page and the selection and is remembered in localStorage
(`storylight.winnowDetails`); it has no key (I is Develop's eyedropper). JW chooses one later and the other, and this toggle, are deleted.

### 3.1 Entering and leaving

**The view is called Winnow** (JW, item 128, 2026-09-12: "ok go for it",
on the Code Reviewer's recommendation; "Survey is actually a terrible name
for this... that's Lightroom's word"; "pick" and "cull" were ruled out, they
clash with the flag and the culling workflow). Its command is `/winnow`;
**`/survey` is an alias** for Lightroom users (JW: "/survey ... it's a
non-terrible alias for LR users"), an entry in the palette's word table,
never a second command. "Winnow" is unused anywhere in the repo (grep,
2026-09-12). Below, "the view" means Winnow. Three ways in, one state:
- a toggle in the drawer header;
- the command **`/winnow`** in the palette (#528), with `/survey` mapped to it. It is a view command, like
  `/search`, so it takes no target: in an open stack it toggles the view over
  the stack, or over the selected frames when two or more are selected. The
  registry id and the palette word follow commands-and-ops.md and
  command-palette.md (the word table maps `winnow` and `survey` to it);
- the key **W** (JW, item 127, 2026-09-13: "ok, let's start with W"; free in
  KEYMAP, `ui/library.js` ~:215; plain W, not Ctrl+W, which most apps use to
  close a window), bound through KEYMAP and the registry like the others, so
  it can be rebound in Settings.
The same toggle, key or Esc returns to the grid. **The toggle is remembered per stack**
(JW, item 125: "toggle remembered locally", then "yes each stack remembers its
setting. As with other local settings, that is forgotten after whatever time
period I previously specified."). That period is SPEC §1 item 1's remembered
UI state, "at least two months", whose open details are #524 (JW items 49-52).
Until #524 is built: localStorage keyed by the stack's stable id (as the
drawer height is today, `LOUPE_H_KEY:<stackId>`, ui/library.js ~:1858), each
entry with its last-used time, entries unused for 60 days dropped when the
drawer opens; a missing or unreadable entry means "grid". When #524 lands,
the view moves onto its store and rules.

### 3.2 Layout

All frames of the stack (or the selected ones, when two or more are
selected), each as large as the space allows. JW's reference is Lightroom's
Survey (his screenshot, 2026-09-12: ten portrait frames of Greenland Creek
Falls in two rows of five, filling the whole centre area, thin gaps, no
captions). So: pick the rows x columns that make the frames largest for this
count and their aspect ratios; frames of one orientation get equal cells;
mixed landscape and portrait frames share a row height and keep their own
aspect. The view takes the drawer's full height (the drawer's "full" state). Each frame shows its flag, rating and the trophy. The
current-image cursor and P / X / U work exactly as in the grid; X dims a
rejected frame in place rather than removing it, so the layout does not jump.
**All frames, not 2-up** (JW, item 124: "it's the 'survey' view that I'm thinking
of"): every frame of the stack, or the selected ones when two or more are
selected.

Images: `thumb://` at the size the layout needs (up to 1024 px, the cache
limit) for the overview; above 1024 px the embedded preview through a new
`preview://` path that shares `preview_crop_jpeg`'s decode.

### 3.2a Pages, and a second pass over the picks (JW)

JW (2026-09-12): "I think what we will have to do is pages. If we have 50
'high-speed shots of basically the same thing', maybe just pick looking at 8
at a time, then once we're done, we'll make a second pass of the selected
ones, to get best-of-the-best."

- **Pages of at most 8** (a constant beside the stack cap, #580). A stack of
  8 or fewer is one page. A larger one (true duplicates may exceed the cap,
  e.g. a 50-frame burst) is cut into pages in capture order, sized evenly
  (50 -> 7 pages of 7-8, not six 8s and a 2). The header says "page 3 of 7";
  PageDown / PageUp and buttons move between pages; the arrow keys cross
  page edges.
- **Pass 1** is ordinary flagging: P / X / U on each page.
- **Pass 2** starts when the last page is done (a button "Winnow the picks", a working label: "Compare" is taken by the HDR merge screen's Compare view, hdr-merge-plan.md 4b;
  and offered automatically when the user leaves the last page): the view
  shows only this stack's picks, paged the same way, so the best of each
  page meet. Repeat while there are more than 8 picks.
- **Pass 2 needs no new mark** (JW, item 126, 2026-09-13: "yes, option to
  un-pick"): un-picking (U) or rejecting (X) a pick sends it back, and
  whatever is still picked at the end is the result, the same flags
  Lightroom and the XMP sidecars already carry.

### 3.3 Press and hold to zoom all

- Hold the pointer on a frame for ~300 ms without moving (a move first is
  still the drag that makes a stack; a quick click still selects). Every frame
  shows a 100% crop centred on its matching point; moving while holding pans
  all of them together; releasing returns to the overview.
- **The matching point.** In the frame held, the point is where the pointer
  is. In the others:
  1. If the point is inside a face box, the matching point is the same spot
     in the corresponding face of each other frame (the face nearest the same
     place, matched by position and size), so the eyes line up even when the
     subject moved or the camera turned. This is the common case for people.
  2. Otherwise, the same point after a small registration of each frame to
     the held one. **A stack is a set of near-duplicates** (JW, 2026-09-12:
     "assume that stacks are VERY similar"; his screenshot's stack of ten
     different compositions is what stacks should NOT be, #580). So frames
     differ by handheld drift: a shift of a few percent, maybe a little
     rotation or zoom. Start with the shift-only alignment the HDR spike
     uses (`crates/pipeline/examples/hdr_spike.rs`), on the overview images;
     measure on JW's stacks after #580 how far the zoomed points land from
     each other, and add scale/rotation only if the numbers show it is
     needed. Mixed orientations should be rare in a tight stack; a frame of
     the other orientation is treated as not matched (rule 3).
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

### 3.3a The old "survey" wording

The Claude skills and tool texts use "survey" as a verb for sampling a shoot
with contact sheets (skills/storylight/SKILL.md "survey -> cull -> rank ->
render", skills/storylight-photo-album/SKILL.md, crates/mcp-proxy/tools.json
sheet_list and sheet_get, an mcp.rs comment at ~:695). With `/survey` now an
alias for Winnow, the same landing rewords those to describe the action
("look over the shoot with contact sheets"), so "survey" means one thing.
Claude-facing text, not a new name.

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

1. (124, answered) All frames side by side, not Lightroom's 2-up
   Compare.
2. (125, answered) A toggle, remembered per stack, forgotten like other
   remembered UI state (#524). Compare always when a stack opens, a toggle, or remembered per stack?
3. (settled by the planner, technical, not asked) Matching point:
   face-first when the held point is on a face, else the shift registration,
   as in §3.3.
4. (127, answered) The key is W. Winnow, `/winnow` and the `/survey` alias
   are settled (128). "Page" and the pass-2 button's label "Winnow the picks"
   are working words; JW can rename them when he sees them.
5. (126, answered) Pass 2: un-pick or reject to send a pick back; the survivors are the result. No new mark.
