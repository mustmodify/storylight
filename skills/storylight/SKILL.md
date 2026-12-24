---
name: storylight
description: How to use the Storylight photo app's MCP tools (mcp__storylight__*) to look at, cull, rank and export the user's photos - the tool menu, what each returns, and the look over -> cull -> rank -> render workflow. Use whenever a task involves the user's photo shoots, collections, stacks/stacks, picks and rejects, contact sheets, or exporting JPEGs from their raws.
---

# Using Storylight

Storylight is the user's raw photo editor and library. Its MCP server lives
**inside the running app**; the `storylight` MCP entry is a thin relay to it.
If the app is closed, every tool replies "Storylight is not running" - ask the
user to open it, then retry (the relay reconnects by itself).

Installed by Storylight's "Set up Storylight for Claude Code" button and
overwritten on the next setup; the source is `skills/storylight/SKILL.md` in
the Storylight repo.

## Words

- **catalog** -> **collection** (one shoot = one folder) -> **stack** (a *stack*:
  a run of similar frames the app grouped) -> **image** (one file).
- A stack is a *draft* (the algorithm's suggestion) or *kept* (the user shaped
  or named it). Both have a `stack_id`.
- Everything is addressed by uuid (`collection_id`, `stack_id`) plus filename
  within a collection. Never guess ids - list first.
- **Scores** are one 0-4 report-card scale: 4 A, 3 B, 2 C, 1 D, below 0.7 F.
  **3.0 / B is healthy** - don't treat anything under an A as a problem.
  - *acceptability* = "is this frame usable?" - its weakest issue: sharpness, blown
    area, and (from the person and face passes) the main person's and face's
    light and sharpness, and closed eyes. It cannot see expression, gesture or the
    moment. `frame_analysis_get` says why a frame got its grade. This is what `min_score` filters on. Its thresholds are fitted
    to detailed subjects: fog, haze, sky, and shallow depth of field or a blurred
    foreground can grade D/F while the subject is sharp. Judge with your eyes.
    Blown highlights are judged on the raw once it has been checked (every colour
    channel clipped on the sensor), otherwise on the camera's JPEG preview, which
    clips first: a preview-blown frame can still have a stop left in the raw. Raw
    checks run in the background for frames the preview flags (the worst frame of
    each stack and exposure first; its siblings get an inference that names its
    source frame), and for any frame opened in Develop. `frame_analysis_get` says
    which one a frame is judged on; until its raw is checked, a blown grade may be
    too harsh.
  - *rank_score* = "which of these usable frames is best?" - sharpness .60,
    exposure .20, contrast .12, colour .08. Only for ordering a burst. With a
    judged face, the sharpness is the face's, and closed eyes cap it (a blink
    sinks the frame). Lids lowered across 3+ frames of a burst (a held look
    down, or eyes closed on purpose) are a pose and cost nothing; a lone frame
    with lowered lids on a bowed head reads as looking down.

## Locked collections

The user can LOCK a collection with a password of its own in Storylight. You can always see that it exists and that it is locked
(`collection_list`, the `access` column), by name only: no counts, dates, folder, covers or tags.

- While it is locked, every tool that names it (a `collection_id`, a `stack_id`, a path), to read or to write, is refused with one
  sentence: "<name> is locked. Unlock it in Storylight to let Claude work in it." Nothing partial comes back.
- `photo_search` over the whole catalog leaves locked collections out and says how many it did not search ("2 locked collections not
  searched").
- You cannot unlock anything and no tool takes a password. When you are refused, say so and ask the user to unlock the collection in
  Storylight; do not retry, and do not look for another way in.
- When they unlock it, it is open to you for the same few minutes it is open to them (`collection_list` shows "unlocked in Storylight for
  N more minutes"), then it closes again by itself, or sooner if they lock it.
- Archived and Sensitive are the user's own marks for clutter and for what they keep off the main screens. They change nothing for you:
  you may work in those collections as in any other.

## The tools

| Tool | Use it to | Cost |
|---|---|---|
| `screen_get` | see what the user is looking at in the app: the screen, the open collection (name and `collection_id`), stack, the photo in front and the selected photos. **"The current photo" = leave `collection_id` and `filenames` out** of a per-photo tool (`develop_get`, `histogram_get`, `frame_render`, `photo_flag_set` and the like); the reply names the photo it used | instant |
| `collection_list` | get `collection_id`s, with each shoot's frame count, dates, stacks and whether tags are ready, and its `access` (`locked`, `unlocked in Storylight for N more minutes`, `archived`, `sensitive`) and its `status` (the user's own named, coloured status for the collection, such as Unprocessed, To post or Done and posted; `-` is none) (start here) | instant |
| `collection_status_set` | set or clear a collection's status (`collection_id`, `status`: a name from `collection_list`'s status line, or null / "" to clear). Kept in the catalog, not the Lightroom sidecar. One undoable step. Use it only when the user asked | **writes the user's catalog** (one undoable step) |
| `frame_list` | enumerate a collection's filenames, flags, capture times, camera-fact tags; filter `flag:"pick"` etc. `sort:"time"` gives shoot order (filename order is not, when the camera's counter wraps, e.g. _T1A9999 then _T1A0001) | catalog only, fast |
| `sheet_list` | a collection's stacks in shoot order: `stack_id`, name, size, first-last frame (singles listed apart) | fast |
| `sheet_get` | **see** frames as a numbered contact sheet (image + key) - a stack (`stack_id`), chosen `filenames`, or a whole-shoot sample (`collection_id` + `stride`). Every tile is the photo as it is NOW (Storylight's own render, edits shown); a missing or stale one is drawn for the call and the key's "Pictures" line says how many; a photo that can't be drawn is named with the reason, never replaced by the camera's JPEG. `original:true` = our render of the raw with no edits. `filter` (see below) takes all the frames the app's Filter shows, paged by `count`/`offset` | ~10 s cold, 2-4 s warm |
| `crop_get` | **loupe**: a 100% crop of one frame at x/y, to check focus by eye. With `filenames` (2-8 frames of a burst) it returns ONE numbered image of the same x/y region of each, side by side, so you can pick the sharpest, or the one with open eyes, in one look | the developed photo at 100% (edits shown), a few seconds a frame; `original:true` = the raw with no edits; the camera's own JPEG is never given |
| `histogram_get` | **numbers about the picture as developed** (1-16 `filenames`, or `filename` for one): per-channel percentiles and the share clipped at black and at white, measured on the same render `frame_render` makes. `edited:false` measures the photo untouched, so two calls give a before/after of a Develop edit. `region:{"box":[x1,y1,x2,y2]}` (long-edge proportions, as everywhere) also measures inside a box you name, such as a patch of backdrop; `region:"face"` or `"person"` also measures inside the stored face or person boxes (up to 4, through the crop; a photo whose edit rotates or flips it says the boxes are not mapped; a frame with no face says so). Each box has `box` (long-edge proportions of the full-size photo, 6 decimals: the unit every tool takes, so it can be passed on as it is), `box_pixels` (the same in pixels) and `box_in_crop` (proportions of the developed, cropped picture, only for reading where the numbers were taken; never pass it to a tool). JSON, in the order asked | develops each photo on the GPU |
| `stack_rank_get` | order a stack by sharpness + tone, mark the winner or a tie | ~1-1.5 s per frame cold; fast warm |
| `frame_metrics_get` | quality of named frames (`filenames`, or `filename` for one) + a grade histogram of them | decodes (cached) |
| `frame_analysis_get` | every measurement of named frames (`filenames`, or `filename` for one), grouped (tags, light, blown-out area, tone (the one brightness/contrast/colour measurement the rank's exposure, contrast and colour grades and the develop-state tags all read, each number with its grade and the tag it feeds), detail, colour, people and faces, person, face, shot, library, quality) with grades; its Tags lines are exactly what `photo_search` finds the frame by, per kind; why a frame scores as it does (a dark or unevenly lit face, sun blown out on the subject) | decodes once if not stored |
| `photo_search` | find frames by tag (`night`, `underexposed`, `blown-highlights`, `telephoto`, `person`, `people`, `face`, `no-people`...), or by `caption` text (what the user or you wrote with `photo_caption_set`; `frame_list` shows a caption column once a folder has captions) | fast |
| `capture_time_list` | diagnose a wrong date (EXIF vs file time) | fast |
| `frame_render` | export web-sized JPEGs, developed: the user's Develop edits and crops are applied; `min_score` skips soft frames. `mask:"<id>"` (one photo; `overlay:"alpha"` for its grey alpha) draws that mask over the render like Develop's overlay. Name frames by `filenames` (or `filename` for one) or by `flag:"pick"` (+ `exclude`); `long_edges:[1600,480]` writes several sizes from one develop (`<name>-<edge>.jpg`); `quality` / `max_kb` set the JPEG size; `settings:{exposure:0.5,...}` (the `develop_set` keys) is a DRY RUN: the stored edit plus those settings, rendered, nothing saved, so try a look before you apply it; above 20 frames the reply is a summary and `manifest.json` in `out_dir` lists every file's pixel size. (`sheet_get` is the fast preview.) | decodes and draws on the GPU; about a second a frame up to 4096 px |
| `develop_get` | each named photo's current Develop settings (defaults filled in, a raw's capture sharpening and colour noise reduction shown) and `changed`, the ones that differ from an untouched photo; read it before you edit, and to copy one photo's edit to others | catalog only, instant |
| `develop_set` | put Develop settings on a photo (`filename`) or on several as ONE undoable step (`filenames`, the same settings on each; a missing photo or unknown setting refuses the whole call). `mode: "add"` adds the numbers to each photo's own value, kept in the slider's range ("brighten each by 0.3 EV": `settings: {exposure: 0.3}`, `mode: "add"`) | **writes the user's edit** (`filenames`: one library-history step, `history_undo` with no scope; `filename`: that photo's own history) |
| `develop_wb_eyedropper_run` | the white balance eyedropper: set a photo's Temp and Tint from a spot that should be neutral (a white dress, a grey card). `x`, `y` are the spot as long-edge proportions of the full-size photo (see Develop and masks); a small patch is read before any white balance and clipped or black pixels are ignored. A spot that is too dark, clipped, or a strong colour is refused with the reason. A cast stronger than the Temp and Tint sliders reach is refused too | **writes the user's edit** (that photo's own Develop history: `history_undo` with `collection_id` + `filename`) |
| `develop_vibe_list`, `develop_vibe_set`, `develop_vibe_run`, `develop_vibe_remove` | the user's saved looks (vibes, #649): list them; save a photo's settings by group (`light`, `colour`, `detail`, `effects`, `geometry`; the first four by default) under a name (`filename`, `name`, `groups`); apply one to photos (`filenames`, `name`) as ONE undoable step; delete one by name (`_remove`: only the look goes, no photo or edit) | `_set` keeps a look, it changes no photo; `_run` **writes the user's edits** (one library-history step, `history_undo` with no scope) |
| `develop_look_run` | make photos look like another photo (`collection_id`, `from_filename`, `filenames`): measures the developed picture of `from_filename` and sets each target's Light and Colour sliders (Exposure to Saturation) to match it, whatever light it was shot in; nothing else on a photo changes. `strength` (0-100) blends; `only: "light"` solves just Exposure, Contrast, Highlights, Shadows, Whites and Blacks and leaves Temp, Tint, Vibrance and Saturation as they are (`only: "colour"` the reverse); `dry_run` (at most three photos) writes nothing. The answer gives per photo the values put and a residual (under 5 is a match). The album agent's Match Exposure and Match Colour in one call. For "do what that edit did" use a vibe instead | **writes the user's edits** (one library-history step, `history_undo` with no scope; over three photos a task) |
| `photo_flag_set` | set/clear pick/reject flags (`collection_id`, `filenames`, `flag`: `pick`, `reject` or null) | **writes the user's catalog** (one undoable step) |
| `photo_caption_set` | set or clear a caption on photos (`collection_id`, `filenames`, `caption`: text, or null / "" to clear): a line about the photo, kept in the catalog and written to the Lightroom sidecar as its description. One undoable step for the whole call | **writes the user's library** (`history_undo`, no scope) |
| `stack_set` | make a stack from frames (`collection_id`, `filenames`); with `stack_id`: add, remove, merge stacks, rename, or `dissolve: true` (photos untouched) | **writes** (each call one undoable step) |
| `command_list` / `command_run` | every command the app runs, with its raw request schema; run one by id (only those with an agent tool) | `command_run` **writes** the way the command does |
| `history_list` | see recent library changes, who made them, applied or undone; with `collection_id` + `filename`, one photo's Develop edits | fast |
| `history_undo` / `history_redo` | step the library history, exactly like Ctrl+Z / Ctrl+Shift+Z; with `collection_id` + `filename`, that photo's Develop history | **writes** - undoes your own newest step; if the user's is on top, nothing changes and it says so (pass `step`, the `history_list` id of the newest step, to undo it on purpose) |

Tags only exist after the collection has been opened in the app once.

## Workflow: look over -> cull -> rank -> render

1. **Look over the shoot without opening files.** `sheet_get {collection_id, stride}` shows
   every Nth frame of the shoot; `sheet_list` (stacks in shoot order,
   first-last frame each) + `sheet_get {stack_id}` walks it stack by stack. A
   collection nobody has opened in the app has **no stacks**: look it over by
   stride and skip step 2's `stack_rank_get`. ~20-tile sheets map the shoot and
   show obvious rejects; they do **not** show eyes or expressions reliably (a
   20-tile sheet hid closed eyes). A vision model downscales each image to
   ~1.15 MP, so for detail use few tiles and a big tile: **4-8 tiles at
   `tile` 700-1100**.
2. **Cull bursts.** `stack_rank_get` per stack orders frames by sharpness and tone
   and marks near-ties (within 0.05 - noise) as `[tied for top]`. For
   landscapes and still subjects its winner is a good default. **For people
   and events, expression and gesture decide** - the score sees the main
   face's sharpness and whether its eyes look closed (issue `eyes-closed`),
   not expression or the moment; before faces counted, its winner disagreed
   with a photographer's eye in 4 of 5 stacks. Use it to break ties between
   moments you already like, and to drop blinks. It is slow cold (~1-1.5 s per frame; a 40-frame stack can
   take a minute), so rank the stacks you care about, not all of them.
3. **Check finalists.** `frame_metrics_get` on the chosen filenames. Its
   acceptability grade is its weakest issue (sharpness, blown area, the main
   person's and face's light and sharpness; `frame_analysis_get` names the issue
   behind a grade), and it **misreads two kinds of photo**:
   low-texture scenes (fog, haze, sky) and **shallow depth of field or shots
   through a crowd** (the blurred foreground drags it down) - sharp frames
   grade D/F. When a grade is in doubt, look: `crop_get` on the eyes or the
   subject shows it at 100%, and your eyes outrank the grade.
4. **Render.** `frame_render {collection_id, filenames, out_dir, long_edge}`
   (`out_dir` an absolute path; a relative one is refused), plus `min_score` only when step 3's histogram says the grades mean something
   for this shoot. Report skipped frames to the user; don't drop silently. A
   frame whose source is smaller than `long_edge` is never enlarged: it is
   written at its own size and the reply names it with that size; tell the
   user. The JPEGs are developed: the user's Develop edits and crops are applied,
   as they see the photo in Develop (a photo with no edits gets Develop's
   default look). `history_list` (`collection_id` + `filename`)
   shows what a named photo's edits were.

   **Recipe: render an album's picks.** One call, no typed file list:
   `frame_render {collection_id, flag:"pick", long_edges:[1600,480], max_kb:400, out_dir}`
   (add `exclude:[...]` to drop some). `1600` is the lightbox image and `480`
   the grid thumbnail, both from one develop of each frame, written as
   `<name>-1600.jpg` and `<name>-480.jpg`. `max_kb` finds the highest JPEG
   quality that fits (never below 60) and the reply says the quality used and
   names any file still over. Without `quality` or `max_kb` the files are
   quality 100: 1-2.5 MB each at 1600 px, far too big for a web album. Above 20
   frames the reply is a summary; read `manifest.json` in `out_dir` for each
   file's width and height (for the `<img width height>` attributes), or pass
   `verbose:true`. **Render a big job in chunks of about 50 frames per call**
   (e.g. `filenames` in slices of 50, same `out_dir`; the manifest keeps
   growing across calls), not one 400-frame call: a call that long can hit the
   client's timeout and holds up every other tool while it runs. Leave `out_dir` out and the files go to
   `%USERPROFILE%\Pictures\Storylight renders\<collection name>`; a folder whose
   longest file path would pass 240 characters is refused. To put the frames in
   shoot order (an album reads in the order it was shot), `frame_list` with
   `sort:"time"`: filename order breaks when the camera's counter wraps.

**Respect the user's culling.** Existing picks and rejects are drawn on sheets
and listed by `frame_list`; the user's judgement outranks a score. Only call
`photo_flag_set` when the user asked you to flag - each call is one step in the
library history (shown as "Claude: ..."), so it can be undone, but it is their
catalog. `history_undo` and `history_redo` undo only YOUR newest step: if the user's step is on top
(they acted while you were thinking) nothing changes and the reply names it. To undo a step on purpose, pass
`step`, its id from `history_list`, which must be the newest. The same goes for stacks: reorganise them
(`stack_set`) only when asked, and prefer
one `stack_set` call per intended change (e.g. `merge_stacks` plus a rename)
so the user can undo it as a unit. A frame lives in one stack at most, so adding
it to a stack takes it out of its old one.

**Images come from Storylight.** Don't extract embedded JPEGs, decode raws,
rotate or montage images yourself; if the photos aren't in Storylight yet, ask
the user to add the folder (Library -> "+ Add collection") and open it once.

## Develop and masks

**One unit for every place on a photo: LONG-EDGE PROPORTIONS of the full-size photo**, upright (orientation applied), UNCROPPED, from the top-left: the photo's LONG side is 1.0 and the short side is its fraction (a 3:2 landscape: `x` runs 0 to 1, `y` 0 to 0.666667; a portrait the other way). A size is in the same unit, so **a circle is `rx` = `ry`**. For pixel-exact work give 6 or more decimals (pixel i covers [i, i+1), its centre is i+0.5; one pixel of a 50,000 px side is 0.00002). Out-of-bounds values are refused with the bounds named, and every reply that places something says where it landed in both proportions and pixels, with the frame's size, so a slip shows. `crop_get` reports its box in them (scale 1) and in pixels, `develop_get` returns mask places, removals and `crop_box` (the crop is one box, not four insets) in them, `frame_analysis_get` lists boxes and face landmarks in them, and `crop_get`'s x/y, `develop_hue_get`'s and `develop_wb_eyedropper_run`'s x/y, a radial's `cx cy rx ry`, a linear's `x0 y0 x1 y1`, a polygon's `points` and `crop_box` take them. Anything written another way (pixels, percent, the pixels of an image a tool returned, the cropped view Develop shows) goes through `units_convert` first: `{from, to, points | sizes | rects}`, naming the photo (`collection_id` + `filename`) or its `width` and `height`.

- **Read before you set.** `develop_get` (`filename` or `filenames`; leave the ids out for the photo in front) lists a photo's settings and its `masks`; `develop_set` `masks` REPLACES the whole list, so send back the ones you keep.
- **Shapes.** A radial takes `angle` (degrees, clockwise, about its centre; 0 is rx across and ry down). A `kind: "polygon"` takes `points` ([[x, y], ...] long-edge proportions, 3 to 256, closed from the last to the first) and `polygon_feather` (0 to 1, a fraction of the photo's shorter side: it eases in from the edge). All of a photo's polygons together may have 2048 points; over a limit the call is refused by name.
- **Limits.** A photo has at most **16 masks**, a mask at most **16 components**. Over either, the call is REFUSED by name ("mask 'lips' has 17 components; at most 16") and changes nothing; nothing is silently dropped. Fit a mask in 16 components or split it into masks that read each other (`kind: "mask"`).
- **Colour ranges.** `develop_hue_get` (x, y as long-edge proportions) tells the hue and saturation of a spot, as a hue range mask reads it (add `x2`, `y2` for the hue by saturation histogram of a box, or `mask: "<id>"` for the histogram of the pixels one of the photo's masks selects, no spot needed); a `kind: "hue"` component with that centre and a `width` of 20 to 40 selects the colour.
- **Check what you did.** `crop_get` at the spot shows the developed photo. An edit you make repaints the photo if it is open in Develop; every `develop_set` is one undoable step (`history_undo` with `collection_id` + `filename`).
- **Flatten** (`develop_set` `flatten: "<mask id>"`) bakes a mask made only of places (radials, gradients, stored selections) into one stored selection; a mask that reads the photo's colours cannot be flattened yet.

**Recipe: make a set match** (one backdrop that comes out a different colour in each photo, say).

1. **Pick the reference.** Ask the user which photo looks right.
2. **Colour.** `command_run` the command `develop.wb.match.run`: `{from, x, y, paths}`, where `from` and `paths` are the photos' full paths and `x`, `y` are a spot on the backdrop, or another neutral area, as long-edge proportions. Where the framing differs, `spots` gives a photo its own `{x, y}`. It solves Temp and Tint only, as one undoable step. Try `dry_run: true` first; a `residual` under 0.01 is a match.
3. **Brightness.** `develop_look_run` with `only: "light"` from the same reference, which leaves the white balance you just matched alone.
4. **Check.** `histogram_get` with a `region` box on the same patch of each (compare `r_over_g` and `b_over_g`), then `frame_render` the reference and the others and compare them.

## Calling a tool from a shell

Prefer the `mcp__storylight__*` tools (load them first if your session lists them
as deferred). If they aren't available at all (or you need a tool added after your
session started), the relay has a one-shot mode. It is not on PATH; this is
where it was when this skill was installed:

```
"{{STORYLIGHT_MCP}}" list                 # every tool, one line each
"{{STORYLIGHT_MCP}}" list sheet_get       # one tool: full description + arguments
"{{STORYLIGHT_MCP}}" call sheet_get '{"collection_id":"...","stride":10}'
```

`call` prints text replies and saves images to temp files, printing their
paths - open them to look. Exit codes: 0 ok, 1 the tool reported an error,
2 bad usage, 3 Storylight is not running.

**Storylight not running and nobody to ask** (an unattended run): stop and
report. Don't launch, kill or restart the app yourself - an agent-launched copy
can see a different catalog than the user's (Windows redirects its AppData).
