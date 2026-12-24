# Naming

How things in Storylight get their names, and the names JW has already ruled
on. Read this before proposing a name. The detailed conventions for command
ids and MCP tools stay where they are enforced
(docs/design/commands-and-ops.md §3.3a, README "MCP"); this page links to them
rather than repeating them.

## 1. JW names things

JW, 2026-09-06: "I want to be most involved in naming things ... Names
matter." (AGENTS.md, "Roles".)

**Internal names don't wait** (item 155, JW 2026-09-13: "yes but I do want to
be involved in naming new, large concepts and would like a chance to review
what was decided"). Rust and JS function, type, constant and module names
follow the conventions (§2, §4) without asking. Each new one goes on the list
in §7, so JW can review what was decided.

**Everyday words don't wait either** (JW 2026-11-29, store 232: "I said I
wanted to be involved in word choice but I meant for the important, reused
pieces of the code, not every menu. Go ahead and pick things. I'll let you know
if it's an issue."). Menu items, labels, help lines, setting labels, card and
toast text: the Tech Lead picks them, following §2 (grep first, one word one
concept), and lists the new ones in §7 so JW can review them.

**These still go to JW first:** a new large concept (a new kind of thing in the
app, like stack, Winnow or draft), and the important, reused names: the app's
own nouns (stack, collection, look, vibe, place), and names many screens,
commands or MCP tools share. Ask as a question before it is
built: one question at a time, with a number from the Code Reviewer, a line on
what the thing does, and the grep result (below). Until he answers, use a
working name and say it is one. When JW asks for options, give them, each
with the grep result and a recommendation; otherwise ask what he wants to call
it.

## 2. One word, one concept

JW, 2026-09-12, after "event" meant both a shoot on the card (Import) and a
stamped moment in the timing plan: "Using the same name twice is bad." and
"you can see why I like unique names. You weren't sure what I meant."

- **Grep first.** Before proposing a name, search the repo, the plan docs and
  the Claude-facing text (skills, `tools.json`) for it. Say "not taken: grep
  shows no other use", or name the collision.
- **On a collision, three plays** (JW's words, 2026-09-12): rename the new
  thing; "sometimes renaming the other thing"; or "RARELY leaving both" when
  they cannot be confused (his example: `table_a.status` and
  `table_b.status`). Say which play and why.
- **Reuse before inventing.** If the concept already has a name, use it.
  Example (2026-09-12): a builder proposed `FrameMeasure` for one frame's
  measurement; `analysis::Measured` already was that, so it was made public
  instead of adding a second word.

## 3. Find out which word is actually ambiguous (the dev / debug example)

When two things share a word, don't assume the newer one is the problem.

JW asked (2026-09-13): "Is calling it dev mode ambiguous? In rails dev
(development) is also an environment." In the code, "dev" meant three things:
the **Developer mode** setting (Settings > Advanced; it shows the `<dev>` tab),
the **dev build** (Cargo's default profile, the unoptimised build JW runs), and
the **dev tools** (the `storylight-dev` MCP server the Claude sessions use).
The first answer was to rename the setting. JW looked again: "So dev_mode
turns on dev_tools in the dev build. I imagine it turns them on in the non-dev
build also? Seems like 'dev build' is the ambiguous one". He was right: the
setting is stored in the catalog and works in any build, so it was never tied
to the build. Cargo names the profile `dev`, but writes its output to
`target\debug`, and "debug build" is the common term. So the setting keeps
its name and the build gets the other word. JW's reason, in his words: "the
primary ambiguity (from my perspective) is simply that development mode could
be used in a production build AND a debug build. So calling the build 'dev'
makes me think that's the only place you could use dev mode."

**Ruling (JW, item 137, 2026-09-13: "ok, debug it is"):** the build is the
**debug build** in docs, code comments and conversation (JW's exe is
`target\debug\storylight.exe`); **Developer mode** stays the setting's name;
"dev" alone is only Cargo's profile name and the dev tools' server name.

The lesson: list every meaning of the word, ask which one has a better word
available, and rename that one, which is not always the newest.

## 4. Conventions in the code

- **Commands** (the registry, the bus request topics): `resource[.property].verb`,
  noun first, the verb always present and from a fixed list. docs/design/
  commands-and-ops.md §3.3a, enforced by a test.
- **MCP tools** (the app's): the command id with `.` -> `_`, noun first, verb
  last (`frame_list`, `photo_flag_set`). README "MCP".
- **Dev tools** (`storylight-dev`): noun first, verb last, the verb `add`, `set`
  or `list`, no prefix (JW, 2026-09-06: "yes consistency"). CONTRIBUTING §2;
  `crates/devtools/src/serve.rs` tests the shape.
- **Facts on the bus** are named for what happened, past tense
  (`photo.added`). docs/design/messaging.md.
- **Rust functions and types** follow Rust's own conventions; the noun-first
  rule does not apply to them (item 135). The one-word-one-concept rule
  does.

## 5. Rulings so far

| Name | For | JW's ruling |
|---|---|---|
| **stack** (stack retired) | a run of near-duplicate frames grouped in a collection | item 150, 2026-09-13: "stack it is" / "stack everywhere". The reason to remember: P is Pick, so the key is S for stack (#589). The rename everywhere is #590 |
| **Graphics memory** (the health menu's row; was "GPU") | the health menu's fourth row and its hover text: how much of the graphics card's memory Storylight uses (`vram_pressure`), not how busy the card is; the wait line says "graphics memory is nearly full". "Storage" stays. The key `vram_pressure` is unchanged | item 284, 2026-11-21: "yes" (#993) |
| **debug build** | the unoptimised build (Cargo profile `dev`) | item 137, 2026-09-13 (§3) |
| **Developer mode** | the setting that shows the `<dev>` tab (and, with #586, the build in the title bar) | kept, item 137 |
| **Smooth** | a mask's local slider (0..100) that flattens the broad, low-frequency luminance of what the mask selects (creases and ridges in a paper backdrop, about 5 to 300 px at 1440 wide) and keeps the grain, colour and falloff; built per edit as a coarse field (`crates/pipeline/src/smooth.rs`, its GPU twin `smooth.wgsl`) | #907, JW 177 and 3247: "that worked pretty well". The one word for it in the UI, the code (`Local.smooth`, `smooth_flatten`) and the palette; not "Backdrop smooth" (that is the menu item Dev-2 builds on it) |
| **Winnow**, `/winnow` | the view of a stack's frames side by side, in pages, with hold-to-zoom (#579) | item 128, 2026-09-12: "ok go for it". "Survey is actually a terrible name for this... that's Lightroom's word"; "pick" and "cull" ruled out (they clash with the flag and the culling workflow) |
| `/survey` | an alias of `/winnow` in the palette's word table, never a second command | item 128: "it's a non-terrible alias for LR users". The Claude-facing text that used "survey" as a verb for sampling a shoot is reworded in the same change (compare-view.md §3.3a) |
| `photo.added` | the fact for a file that landed during an import | item 101 |
| "importing 412 of 1797" | the collection header during an import | item 102 |
| "verifying file" | the import's verify step | item 103 |
| `verify_after_copy` | the setting key for verifying an import | item 104 |
| `throttle_for_job` / `throttle_for_item` | the health throttle per job and per item (`throttle_for` renamed) | item 80, 2026-09-12 |
| `scan_files`, `fingerprint_frame`, `ScanBuffer::push`, `WorkQueue::set_collection_hold` | Rust functions in the scan and the work queue | item 135: kept as they are. The noun-first rule covers commands, tools and bus topics, not Rust functions |
| `thumbnail_cache_carry`, `carry_caches` | carrying a photo's thumbnails and caches along when it moves to a new collection | item 136: "sure" ("carry" is the exact word; "move" was the alternative) |
| "Merge HDR…", screen `hdr` | the HDR merge command's label and its screen | item 156, 2026-09-13: both stay as they are |
| `hdr_confirm_undo` | the setting that asks before undoing an HDR merge | item 156: JW's pick |
| `task.cancel`, verb `cancel` | cancel any running task (the generic cancel, HDR merge and export use it) | item 157, 2026-09-13: "yes". `cancel` joins the verb list (commands-and-ops.md §3.3a) |
| `hdr.merge.run`, `hdr.merge.get` | start an HDR merge; read a merge's state; Claude's tool is `hdr_merge_run` (collection_id + the bracket's filenames; refused unless the Base is in a stack, so its merge is always one undoable step) | item 157; #55 |
| **MediaResource** | a folder set up in Settings > Organize > Folders: a root path Storylight stores, lists, reads and writes photos under. Code and docs only; on screen it is "Folders", or the folder's own name. Not a memory card (that is `Device`). Replaces `OverflowRoot` and `RootKind` (#1135, @docs/design/media-resource-plan.md) | JW, 2026-12-23: "Change to MediaResource. There's no reason to use that word in the UI though." |
| **Synchronize**, `library.sync.run` (tool `library_sync_run`), `sync_library`, `collections.missing_since` | the Library's button (and palette word `synchronize`/`sync`) that takes every folder of photos under the library folder into the catalog, no decode; run again it adds only what is new, and what is gone from the disk is noted (`missing_since`, "Not found on disk"), never deleted (#686) | JW, 2026-09-26: "we do need a "syncronize" button on the catalog"; the word is his (Lightroom's is Synchronize Folder); Tech Lead grep: no clash |
| `photoCopy` ("Copy photo to clipboard"), `photo_clipboard_set` | the keymap action (Ctrl+C by default, rebindable) and the Tauri command that put the photo on screen, with its edits, on the clipboard as a bitmap and a PNG (#682). Named by the Tech Lead's plan: `photo` noun first, `copy` for the action as `copySettings` does | JW 2026-09-26: "pressing ctrl+c ... should copy that image to the clipboard" |
| `hdr.region.set` | change one region's frame choice in a merge | item 157 |
| `hdr.mosaic.open`, `hdr.mosaic.get`, `hdr.mosaic.render` | open a merge's Draft (a task); read its regions; render the Draft picture | for review (4c-3, Dev-3): mosaic = the tiles and regions of one merge |
| `hdr.output.render` | make a merge's saved picture again under its regions' choices (a task) | for review (Dev-3): `render` as in `hdr.mosaic.render`; the DNG follows the choices when asked |
| `develop.copy.open`, `develop.paste.run` | Copy settings (opens the card of setting groups) and Paste settings (onto the open photo, or the selected stacks or photos): keys Ctrl+Shift+C and Ctrl+Shift+V, rebindable; each publishes a fact the screen acts on (`develop.copy.requested`, `develop.paste.requested`) | for review (Dev-3, #647): `copy` and `paste` are not in the verb list, so they are `open` (a card) and `run`; the settings themselves go on photos with `develop.set` `from` + `groups` |
| `photo.collection.set` | move photos to another collection, on disk and in the catalog (one undoable step; undo moves the files back); with a `name` and no `to` it makes a NEW collection in the import template's folder (#485: "Move to a new collection", labelled "Move N photos to <name>"; undo also takes the new folder away when it is empty; refused on an Overflow photo, #870); the MCP tool is `photo_collection_set` | #55: `move` is not a verb (the verb list has `set`), so the photo's collection is a property that is set |
| `photo.export.run` | export photos as full-size JPEGs, as a task (the user's Export control and Claude's tool `photo_export_run` share it; only what Claude exports is history: one undoable step, undo recycles the files if unchanged) | #55: `run` as in `hdr.merge.run`; the tool takes `collection_id` + `filenames` like the other photo tools |
| `photo.label.set`, `photo.label.changed`, MCP `photo_label_set` | set or clear a photo's color label (red, yellow, green, blue, purple) and the fact that it changed; keys 6 to 9 on red to blue, the same key again clears; user-facing term "Color label" | Tech Lead ruling on #111, 2026-09-26: keys as in Lightroom; default names are the colour words Lightroom uses (the old starter names were AI placeholders, not JW's); a sidecar label lands by the slot's name, then by the colour word |
| `collection.status.set`, `collection.status.changed`, `collection.statuses.changed`, `collection_statuses_get`, `collection_statuses_set`, MCP `collection_status_set` | a collection's status (one of the user's named, coloured statuses, or none) and the fact that it changed; the facts that the LIST of statuses was edited; the page's two commands that read and replace the list; user-facing term "Status" (Settings > Organize > Collection statuses; the dropdown in a collection's header; the Library's Filter) | #922, JW 181 (2026-11-15): "separate list, no hotkey. I want a dropdown. Default: orange: unprocessed; blue: to post; green: done and posted". A SEPARATE list from the photo color labels. The UI module is `ui/collection-status.js` (`collStatus*`) so "status" does not clash with the board or the status bar |
| `label.name.set`, `label.name.changed` | name one of the five color labels (its colour stays; only the name is the user's) and the fact that it changed; Settings > Culling "Color labels"; user-facing term "Color label" | Tech Lead on #665, 2026-10-25: the sidecar writes the slot's current name as `xmp:Label`; Lightroom shows the colour only if its own label set uses the same name |
| `screen.changed` | the fact that the UI moved to another screen | item 157 |
| `histogram.ready` | the fact that a photo's histogram has been computed | item 157 |
| `catalog.check_failed` | the fact that the integrity check made after the launch found the catalog damaged (it is set aside and rebuilt at the next start; the page shows a notice now) | #949 |
| **full-view** | one photo at full screen from a stored rendered preview, apart from Develop (#605) | item 168, 2026-09-13: "an image in full-screen is called --- full-view". Its ids in code follow §4 and item 155. Not "loupe" (the stack drawer's word in the code) |
| `/full` | the palette word that opens full-view (#605; joins the word table when full-view is built) | JW, 2026-09-13, right after item 168: "/full" |
| **winnow-view** | Winnow as a whole-window screen of just the stack's photos, a page of up to 8 at a time, each as large as the window allows (#751); the name of the screen, "Winnow" stays the name of the act (`/winnow`, the Utilities action, W). Code: `winnowState`, `body.winnow-view` | JW, 2026-10-11: "winnow-view which looks a the biggest pane here (just the images in the stack) ... other parts of the window (the stacks, titlebar) go away". Grep 2026-10-11: no earlier "winnow-view". Next to **full-view** and **preview-view** |
| **preview-view** | the big photo right of the frame column (the stack drawer narrowed to one column of frames): a single click on a frame shows it big without leaving the stack (#612, #705) | JW, 2026-09-20: "Well I thought it was an extension of the stack-view but I'm ok with preview-view". The clash: "preview" alone is the raw's embedded JPEG (show_preview, Develop's stand-in while the raw decodes). Play: leave both, because the compound is unique, like full-view. So say "preview-view" in full, never "the preview", and keep code ids distinct (`previewView`, not `preview`). It sits inside the stack view (the drawer), as JW sees it |
| **flag control** | the one button in preview-view's info that says Picked, Kept, Rejected or Undecided and opens the Pick / Keep / Reject / Clear flag menu (#731, #1073); code `pv-flagbtn`, `pv-flagmenu` | JW, 2026-10-11: "We don't need pick/reject icons. We need just Pick or Rejected or Unflagged. Click on one and you get a \"dropdown like\" situation". Grep 2026-10-11: no earlier use of "flag control" |
| **stack column**, **frame column** | **stack column**: the stack cards shrunk to half their width and height and stacked one or two wide down the left while a stack is open (level 2 and 3). **frame column**: the open stack's photos as one column, each a shrunk card wide, right of the stack column while preview-view is open (level 3). "Drawer" stays the word for the open stack's photos: at level 2 and the frame column both are the drawer, laid out two ways (#705) | JW and Marion, 2026-10-04, with the Tech Lead's sketch of the three levels. Grep 2026-10-10: no earlier use of either. Not "rail", "strip" or "filmstrip" |
| **Image quality**, **Demosaic**, `rcd_preview_view`, `rcd_develop`, `rcd_export` | the Settings section between Develop and Export that holds picture-quality choices (#711; later noise-reduction defaults, #78), and its first group: how the camera's single-colour sensor dots become full-colour pixels. **Demosaic** stays the one word for this in code, docs and pipeline.md. **RCD** (Ratio Corrected Demosaicing) is the new method, the older one is Malvar-He-Cutler. The three boxes are `rcd_preview_view` (100% zoom and above in preview-view and full-view), `rcd_develop` (the same in Develop) and `rcd_export` (full-size exports and larger), all on by default, stored snake_case like the other Settings keys | JW, 2026-10-04: "Settings > Images > Mosaic Combination > __ Use RDC instead of demosaicing at or above 100% zoom in preview / ... in develop / ... in full-size or bigger exports, or something in that direction." ("RDC" is RCD.) The Tech Lead's call: Image quality for the section ("Images" reads as a section about files), Demosaic for the group ("Mosaic Combination" was a description, and a second word would break the one-word rule). Grep 2026-10-04: no earlier use of any of them |
| `/preview`, `/prev` | the palette words that open preview-view (#612; join the word table when it's built) | JW, 2026-09-13: "also `/preview` or `/prev` yes this could conflict with preview but I don't anticipate using /prev /next that'd be five characters instead of one." So `/prev` never means the previous frame (that stays the `prev` key, an arrow) |
| **eyedropper**, `develop.wb.eyedropper.run` (tool `develop_wb_eyedropper_run`), `wb_eyedropper`, `wb_sample` | the white balance picker (#648): click something neutral and the Develop Temp and Tint are set from it. JW's own word; "pick" is taken (P is Pick, the flag), so the command, the tool and the code say eyedropper. `wb_sample` is the app command that only reads the two numbers the page then sets | JW, 2026-09-20: "White balance eyedropper" (todo #648), Dev-2 grep 2026-09-26: no other use of eyedropper |
| `/back` | the palette word for Back: one level out, exactly what Esc and the mouse's side button do (goBack in ui/library.js), so Back from Develop returns to wherever it came from (#613) | JW, 2026-09-13: "I use the side button but we should have side AND esc AND /back" |
| `/border`, `border_flagged`, `border_selected`, `border_active`, `select_wash`, `--photo-border-w-flagged` / `-selected` / `-active`, `--select-wash` | the palette word and the settings (Settings > Culling, "Photo borders") for the border widths of a flagged, a selected and the ACTIVE photo (1-4 px) and the gold wash over a selected one (0-60 %): `/border active 3`, `/border wash 40`, `/border` alone shows the four. It is the same setting as the Settings page, and not an undo step (#773). "Active" is #719's word for the focus cursor's photo, never "current" | JW, 2026-10-11: "does config allow me to specify border size for flagged / current photos? it should", then "also `/border active 3`"; "active" is his own word in the second message, and #719's. Grep: "border" was unused as a palette word or a setting |
| **collection-set-view** | a screen that lists collections: the Library (every collection that is neither Archived nor Sensitive; today's Library root), the Archived set and the Sensitive set, reached from Utilities > View Collections (#707). Not the `photo.collection.set` command verb | JW, 2026-10-24: "we'll call it a collection-set-view. The 'main view' is the default collection-set view." |
| **Store data to train Auto**, `store_auto_training`, `auto_runs`, `auto.runs.list`, `auto.runs.remove` | the Settings > Develop checkbox (on by default) and the catalog record behind it (#864, schema v35): one row per photo per run of Auto with what Auto measured and proposed, where it was asked from (`source`: button, drawer, utilities, import, tool), the parts it ran with and what Auto Texture decided. Local only, outside the history on purpose (an undo of Auto is itself signal). `auto.runs.list` reads it (`count` and the newest runs); `auto.runs.remove` deletes every row, after Settings' confirm (the verb is `remove`: `delete` is not on the command verb list). The label is JW's own words: `train Auto` was unused anywhere in ui/ | JW, 2026-11-07: "There should be a setting, default on, for 'store data to train auto moving forward'"; names by Dev-1, OK'd by the Tech Lead (board 2863) |
| **Archived**, `collections.archived`, `allow_archiving` | a collection kept off Welcome and the Library view, listed in its own set, still fully searchable; archiving is about clutter, not privacy (#707) | JW, 2026-10-04 and 2026-10-24 |
| **Sensitive**, `collections.sensitive`, `allow_sensitive` | a collection kept off Welcome and the Library view, shown with blurred pictures in its own set, its search results behind an "Other Results" banner; inside it the photos are not blurred. Not confidential: plain thumbnails exist in the cache (#707) | JW, 2026-10-04 and 2026-10-24: "It's not confidential, just ... don't want to show it in the 'main areas'" |
| **import-action-view**, `view.import.basket`, "Import", "Add to import" | the panel on the right of the Import screen that collects what "Add to Import" adds (about 30% of the screen, the events about 70%): everything added becomes ONE collection named after the first event added, the name editable in the panel or on the first event's title (one name, one rename request). Its steps (Images, Options, Confirm) show one at a time, as buttons with an icon, with Previous, Next and Start Import below. Replaces each event's own Import button and its merge checkbox (#794). The code calls the collected events the basket | JW, 2026-10-24: "import-action-view" |
| **Locked**, `collections.lock_hash`, `allow_locked`, `unlock_minutes` | a collection behind a password of its own, typed twice in a modal; only a salted slow hash is stored, nothing is remembered, and an unlock lasts `unlock_minutes` (default 10) in the app's memory only. Not encryption (#707, #708 dropped). Not "Password Protected" | JW, 2026-10-24: "No, locked was better." |
| `show_flag_in_preview` | the setting that turns the flag glow on or off around the big photo in full-view and preview-view (#614); on by default | JW, 2026-09-13: "show-flag-in-preview" (his second try, after "show-preview-flag"). Stored snake_case like the other Settings keys (item 155). Not "halo" (the pipeline's word for a sharpening artifact) |
| Settings sections: **Import**, **Organize**, **Culling**, **Develop**, **Export**, **Keyboard**, **Integrations**, **Advanced** | the Settings tab's sections, a list on the left with each one's settings on the right (#615, built #674) | JW, 2026-09-20. "Library" splits into Organize ("organization / viewing"; "I picked organize") and Culling. Develop stays: "Keep develop it's fine." Integrations is JW's word, for lensfun, Claude Code, Lightroom-compatible edits and model downloads. Not "Browse" (the Browse… buttons) |
| "These settings also available under keyboard" | the help line under the culling keys in Settings > Culling, which are the same bindings as in Keyboard (#615) | JW, 2026-09-20, verbatim |
| **Undecided** (was "Unflagged", was "Normal") | a photo with no flag: no pick, keep or reject. The Filter card's "Undecided", the stack badge ("3 undecided"), the culling bar's "N undecided" ("All decided" when none is left), /show's word, and the MCP tools' filter word (#642, #1073; "unflagged" is still read as an alias) | JW, 2026-09-20: "let's switch from 'Normal' to 'Unflagged' -- I was trying to be clever but it doesn't feel like a good fit." Replaces item 98's "Normal". One word in the UI and the tools; the U key already matches. "normal" stays only as a silent /show alias |
| **Keep** (a flag) | JW's middle flag, between Pick and Reject: a photo he wants to hold on to but has not picked. Stored as 2; the Filter card says "Kept", the menu "Keep", the sheet stamp "KEEP"; Lightroom has no such flag, so the sidecar writes `xmpDM:pick=0` (Lightroom sees it as unflagged) with `storylight:Flag=2` beside it (#1073) | JW (store 260, Tech Lead 368): "Keep", on the K key. The K key itself waits for his answer (store 370): K is "Pick and next" today |
| **thumb**, `thumb_embedded`, `thumb_raw`, `thumb_generated` | the small pictures of a photo, one system (#621). `thumb_embedded`: the camera's own JPEG inside the raw (in the camera's picture style, never shows edits, instant). `thumb_raw`: Storylight's CPU half-size decode of the raw (unedited, about 0.7 s; internal: contact sheets, analysis, slcli, never a Library tile). `thumb_generated`: Storylight's own render on the graphics card as Develop shows it, edits included (#605's rendered cache). Plain `thumb` is the best one available, in the order generated, then embedded (shown as a marked stand-in, #645). No tool hands the camera's own JPEG to an agent (#1091: `thumb-embedded` is not a `crop_get` kind); an agent gets `thumb-generated`, or `original: true` for our render with no edits. In the UI the kinds are written `thumb-embedded`, `thumb-raw`, `thumb-generated` | JW, 2026-09-20: "thumbs should probably have a consistent set of names like thumb-embedded or thumb-raw and thumb-generated", then "thumb-current would be whichever one was available in preference order", then "or just thumb"; a requirement 2026-09-20 ("I think we need to have the consistent system we've been talking about. Camera > rendered preview > some third way"). Grep 2026-09-26: no earlier use of any of the three kind names. "preview" alone still means the embedded JPEG in today's code (see preview-view above): rename those uses to `thumb_embedded` as the files are touched, not in one sweep. `sheet_get` and `crop_get` say which kind they used |
| **vibe** (a saved vibe), `develop_vibe_*` (set, run, list, remove), `develop.vibe.*`, ui/vibes.js, `commands/vibe.rs` | a photo's LOOK saved under a name, and applied to other photos: its neutral and developed looks (`look::measure`) plus the slider values of the chosen setting groups (the groups Copy settings works by, #647), kept in the catalog, listed in Develop's Vibes card ('Copy vibe…' saves one from this photo, 'Apply vibe…' puts one on photos), applied by name (`/vibe <photo> <name>`, Claude: `develop_vibe_run`) as one undoable step (#649, #685). Applying solves to targets relative to the source's own light where a photo was shot in the same light, and copies the values across a change of light. The **built-in vibes** (#828, `pipeline::builtin_vibes`; 15 of them in Clean, Moody, Soft and Time and weather) are ours: authored as slider numbers, their effect MEASURED once over twelve varied photos as a change of look (a median, numbers only), always applied as that change; they head the Vibes card, cannot be deleted, and their names (True to life, Bright and open, Punchy, Vivid, Crisp, Dusk, Low key, Slate, Matte, Haze, Pastel, Aged, Golden light, Cool morning, Overcast lift) are not Adobe's or anyone's. Not the **look** of `develop_look_run` (one photo matched to another, nothing saved), and not a **preset**, a word that stays ONLY for the crop tool's aspect choices | JW, 2026-11-08 (169/170): asked for a name for what had been called a preset, he offered "vibe? look?" ('look' was taken by the look browser #791), then: "I guess 'copy vibe' and 'vibes' tab." The word preset was JW's of 2026-09-20 ("Presets: save a look and apply it to photos, one undo step"). The crop tool's aspect choices (ui/develop.js) were also called presets in the code; they are not vibes: rename them "aspect" as the file is touched |
| **art filter** (in Develop), `develop.artfilter.*`, `art_filters` (planned: #1144 to #1146; until #1144 lands the code calls them built-in vibes) | a fixed recipe that ships with Storylight and goes on top of a photo's own corrections, one at a time: the same numbers on every photo, never solved to it. Develop's ninth button, "Art filters", opens them as a full screen of squares. An art filter is ours and the same everywhere; a **vibe** is the outcome of one of the user's own photos, saved under a name and matched on others. Not the **Filter** card of the Library and collections, which chooses which photos show: that clash is why it is "art filter" and never plain "filter" (only the "No filter" square drops the word) | JW, 2026-12-23: "Vibes are the thing I was talking about where you can kind of save the outcome of a photo. And then filters are more like what we're doing now. So this should be a filter "tab""; then: "You can call it art filter if you want." |
| **match** (a look), `develop_look_run` (design name `develop_look_match`) | make photos look like another photo: `look::measure` on its developed picture, then `look::solve` on each target to ABSOLUTE targets, Light and Colour sliders only (#685, command `develop.look.run`). Not a preset: a preset carries what an edit CHANGED and judges each photo's light first. The design called it `develop_look_match`, but "match" is not on the command verb list (`commands::tests::VERBS`), so it is `run` like `develop_preset_run` and `develop_auto_run`: the Tech Lead may rule otherwise. The album agent's Match Exposure and Match Colour as one call | Tech Lead, 2026-09-26 (design); built by Dev-2 |
| **Waiting Reason card** (Settings label: Show a "Waiting Reason" Card) | the small corner card, #970, that says what the screen is waiting for once something has waited a while (5 s by default). Its heading, "Still waiting on:", stays: the heading and the card's name differ on purpose. Code names are unchanged (`waitcard.js`, `wait_card`, `wait-card-on`) | JW, 2026-12-05: "Show the waiting card should be: Show a \"Waiting Reason\" Card", then, on the heading: "The heading can be different from the title and in this case it makes sense for them to be different." (#1061) |
| noun-first MCP tool names | `frame_list`, `photo_flag_set`, ... (the old `list_frames`, `update_frame` retired) | commands-and-ops.md §3.3a, 2026-09-05 |

Answers not repeated here live in todo #537 (and the question store,
`question_list`, once it reaches every session).
| **marked for change**, the **change dot** (`markForChange` / `unmarkForChange`, `.change-dot`, ui/marks.js) | the small dot in a photo's top-left corner while an operation (Auto fix first; a preset or a paste later) is about to change it, gone when its change lands (#747) | JW, 2026-10-11: "when I select "auto fix" from a stack, the images that are to be fixed should show a dot in corner, call it the "marked for change" dot (presumably will be used again) that disappears when the operation is done." Checked 2026-10-11: no "change-dot" or "marked for change" elsewhere in ui/, docs/ or STYLE.md. |
| **Trained denoise** (sentence case, like the app's other labels) | the noise reduction done by a trained (ML) model, #933: the checkbox in Develop's Noise reduction section, the paste group (off by default) and the Tasks row ("Trained denoise: 40%"); replaces the placeholder "Deep denoise" in everything a person or agent sees (labels, hover texts, MCP descriptions, docs); code identifiers (`deep_*`, the localdata folder `deep-denoise`) stay | store 218, asked as 282, 2026-11-21: "Just call it Trained Denoise or something indicating it's an ML model." (Tech Lead's ruling on the exact form). Off reloads the original in about 1 s, no second texture (no answer from JW, the default stands) |

## 6. Open


- Winnow's working words "page" and "Winnow the picks" (the key is W, item
  127).

## 7. Internal names for JW's review

Item 155: internal names are decided without asking, and listed here so JW can
review them. Add a row when a new public function, type or constant lands
(newest at the bottom). A sha on a branch not yet on main is marked with the
branch. JW's changes go in §5.

| Name | What it is | Crate | Sha |
|---|---|---|---|
| `Bus::wait_idle` | waits until the bus has delivered every queued message (exit flush) | bus | 24cdb67 (wt/exitdrain) |
| `WriterGuard` | holds the catalog's single writer lock for one write | catalog | 99b1f62 (wt/checkpoint) |
| `Catalog::checkpoint_truncate` | folds the catalog's write-ahead log back into the main file | catalog | 99b1f62 (wt/checkpoint) |
| `BackgroundMode` | marks a stretch of file reading as low-priority I/O | library | 0c64948 (wt/nits469) |
| `background_current_thread` | drops the calling thread to background priority | library | 0c64948 (wt/nits469) |
| `work::on_background_job` | says whether the current thread is running a background job | library | 0c64948 (wt/nits469) |
| `Viewport::new_offscreen` | a Develop viewport that draws to a texture, not a window (export) | pipeline | f8cdab4 (wt/export) |
| `Viewport::export_rgb8` | renders the developed photo at full size, tile by tile, as 8-bit RGB | pipeline | f8cdab4 (wt/export) |
| `Viewport::export_fit_rgb8` | the same, shrunk to a long edge, from the half-size working image | pipeline | 9cb917b (wt/export) |
| `Viewport::export_frame_size` | the output size after crop and rotation | pipeline | f8cdab4 (wt/export) |
| `Viewport::gpu_memory_bytes` | GPU memory the viewport holds (export measurement) | pipeline | fc1682f (wt/export) |
| `ExportImage` | the rendered pixels plus their size | pipeline | f8cdab4 (wt/export) |
| `ExportTimes` | per-stage export timings | pipeline | fc1682f (wt/export) |
| `EXPORT_TILE_MARGIN` | overlap between export tiles | pipeline | f8cdab4 (wt/export) |
| `ExportMeta` | the camera metadata copied into an exported JPEG | ingest | 619b7d4 (wt/export) |
| `srgb_icc` | the embedded sRGB colour profile | ingest | 619b7d4 (wt/export) |
| `encode_jpeg` | writes the JPEG bytes with profile and metadata | ingest | 619b7d4 (wt/export) |
| `write_new` | writes a file without overwriting (numbered suffix) | ingest | 619b7d4 (wt/export) |
| `develop_photo` | decodes a photo and applies its edit, ready to render | app | 9cb917b (wt/export) |
| `export_photo` | exports one photo to the export folder | app | eb74b2c (wt/export) |
| `lensfun_folder` | the setting for the folder holding the lensfun lens database, which the user downloads (JW item 171: "a is fine, provide link"); Settings label "Lensfun folder — where you put the lensfun lens database" with the download link; DOM id `lensfun-folder`, like `export_folder`. Named by the Tech Lead: JW said "correct" to leaving this leaf to the Tech Lead | ingest (Settings) | not built (#604) |
| `lens_correction_default`, `lens_correction` | `lens_correction_default` is the setting "Apply lens corrections to new photos" (Settings, default on; DOM id `lens-correction-default`); `lens_correction` is a photo's own choice in its Develop edit (`DevelopEdit.lens_correction`: true, false, or none = follow the setting), the "Lens corrections" checkbox on the Shape tab, the Geometry group of a paste or preset, and `crs:LensProfileEnable` in its sidecar. A photo's first stored edit writes the setting's value into it. One word, "lens correction": not "lens profile" (that is the lensfun data the correction comes from) | JW, 2026-10-03 (#688: "we want to see images with lens correction applied") |
| `catalog-backups`, `backup::make`, `Why` | the folder next to the catalog that holds every catalog backup, the one function that writes one, and why it was taken (exit, startup, pre-vN); a backup is never called a snapshot or an archive | catalog | #88 |
| **View** (the stack header's card) | the button beside Sort on the open stack's header, whose card holds Size (Small, Medium, Large; the three size squares that used to sit on the header) and Grid or Winnow (the normal layout against winnow-view; the W key toggles it too and the card follows). Code `view-stack`, `viewCardHtml`, `paintViewCard`. A later row of it, Show Sharpness, waits for a sharpness measure that passes #187's bar | JW, 2026-10-25: a View button beside Sort with Size, Grid / Winnow ("scroll was the wrong word") and Show Sharpness. It is a header card, kept apart from the "-view" SCREENS (preview-view, winnow-view, full-view), which are screens, not this card. Grep 2026-10-25: no earlier use of "View" as a card name |
| **Midpoint** (the vignette's third row; was "Spread") | the Develop > Other > Vignette row for `vignette_midpoint`: where the shading starts, from the centre outward; a higher value starts it farther out, so it shades less of the frame, the same as Lightroom's Vignette Midpoint, so Lightroom numbers carry over (#616) | JW, 2026-09-13 (item 41): "spread/midpoint is fine". The old label "Spread" with the tip "how far in the shading reaches" said the opposite of what the math does. No sidecar mapping exists for the vignette (xmp.rs writes none), so there is no round trip to check. Grep 2026-10-25: "Midpoint" is used for nothing else in the UI |
| **Grid** (a view), `libgrid.js`, `library_grid`, `libraryGridMount`, view id `grid`, `SLState.GRID_KEY`, `gridStack`, `gridViewOpen`, `body.grid-view` | the ONE word for "just photos in a grid, no stacks", in the UI and the code: the Library page's View card (Covers, Prints, Grid: every photo of the set under a header per collection) and the collection's View card (Stacks, Grid, Bento: every photo the Filter lets through, even cells). The stack's own View card keeps Grid / Winnow, the same word. It was **Photos** (#871) and the collection's flat view was the **Shortlist view** (#839); both are Grid now. `COLLECTION_VIEWS` in ui/header-menus.js holds the three labels in one place. No G key for now (JW 176: his Lightroom habit would switch a collection out of Stacks); the palette word `grid` is fine | JW, 2026-11-08 (#900, #902): "everywhere we show 'just photos in a grid', rename that in the code and the UI to '(G)rid'"; the G key held in 176. Grep: no earlier "grid" view word beyond the stack's Grid / Winnow |
| **Bento** (a view), `bentoPlan`, `bentoSpan`, `body.bento-view`, view id `bento` | the collection's third layout, beside Stacks and Grid: every photo the Filter lets through, no stacks, packed as a bento grid of tiles of different sizes (a picked photo 2x2, a wide one 2x1, a tall one 1x2, the rest 1x1, placed in order in the first free place). The same drawer on the same synthetic stack as Grid, laid out another way | JW, 2026-11-08 (#900): "add 'Bento' which does the obvious -- no stacks, just bento'd images" |
| **shortlist** (the list, never a view) | the photos a collection's shortlist holds (`photo.shortlist.set`, the S key, the bookmark mark); to see only them, tick Shortlisted in the Filter card, in any view. It is not a View card choice any more: a view that also filters made no sense (#900) | JW, 2026-11-08: "it doesn't make sense to have a view that also filters" |
