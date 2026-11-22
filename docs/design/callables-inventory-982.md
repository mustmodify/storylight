# Every callable thing: the inventory (#982 step 1)

Written 2026-11-21 by Dev-1 from the code at main 0a81c8bb. A document only: no code changed. It goes to the Tech Lead for step 2 (the facts per row).
"Callable" here means anything something else can ask the app to do or to answer: a command row, a Tauri handler, an MCP tool, a bus request topic, a key or palette entry.
Counts are from the source, not from memory; a count that moves is a sign this file is old.

## 1. The five places, with their counts

| # | Place | Entries | Entered in | Called by |
|---|---|---|---|---|
| 1 | The command table `COMMANDS` | 60 rows (the todo said 61; the code has 60) | `app/src-tauri/src/commands/mod.rs` | page (bus request), keys (bindings), MCP (`command_run`, plus 34 generated tools), internal senders |
| 2 | Tauri handlers (`#[tauri::command]`) | 131 in `generate_handler!`; 143 `#[tauri::command]` attributes exist in the tree; the 12 not in the list are the 5 in `window_thread_commands.rs` (registered some other way: step 2 to check) and 7 more that are in comments, tests or strings (step 2 to list) | `main.rs` (49), `library_cmds.rs` (38), `ingest_cmds.rs` (16), `timing.rs` (9), `privacy.rs` (5), `fill.rs` (5), `splash.rs` (3), `bus_bridge.rs` (2), `flight_trace.rs` (2), `clipboard.rs` (1), `export.rs` (1) | the page only (`invoke`); 3 are named nowhere in `ui/` |
| 3 | MCP tools | 18 hand-written in `crates/mcp-proxy/tools.json` + 34 generated from rows that carry `mcp: Some(Agent)` = 52 | schema in `tools.json`; behaviour in `mcp.rs` (6955 lines): a hand-written dispatch per tool (`Some("frame_list") =>` and so on, `tools/call` at line 3872) | Claude sessions, the dev's own `storylight` tools |
| 4 | Bus request topics with a receiver outside the table | 12 (section 5) | `ui_writes.rs` (8, one lane), `stacking.rs` (1), `stack.rs` / `history.rs` (2, the reset lane), `main.rs` (test-only `stack.reset` stand-ins) | page, internal |
| 5 | The page's own key and palette handling | 66 mentions of `keydown` in `ui/*.js`; the palette words in `ui/palette-words.js` and `ui/palette.js`; key bindings come from the table (`Binding`) but many keys are hard-wired in the page | `ui/` | the user |

Note the two sides of one thing: 50 distinct bus request topics are sent by the page and 131 handlers are Tauri `invoke`s, so the page has two doors into the app and a request-reply that fits either.

## 2. The command table (place 1)

60 rows. Every row has: `id` (also the bus topic), `label`, `menu` (always empty today), `bindings` (action, label, keys, fixed params), `params` (JSON schema), `enabled`, `run` (returns `Run::Ops` for the executor to apply in one catalog transaction and record in history, or `Run::Done(value)` when the command wrote and recorded itself) and `mcp` (`None` or an `Agent{about, params}`).
What a row does NOT yet say (the step 2 list): what it reads and writes, decision or recomputable, undoable, who waits, order (a lane or none).

Rows by area (ids exactly as in the table):

- photo: `photo.flag.set`, `photo.label.set`, `photo.caption.set`, `photo.collection.set`, `photo.export.run`, `photo.remove.run`, `photo.removed.list`, `photo.restore.run`, `photo.delete.run`, `photo.shortlist.set`, `photo.score.set`, `photo.tag.set`
- label/collection: `label.name.set`, `collection.add`, `collection.name.set`, `collection.remove`, `collection.privacy.set`
- stack: `stack.set`, `stack.name.set`, `stack.order.set`, `stack.reset`, `stack.cover.set`
- develop: `develop.set`, `develop.wb.eyedropper.run`, `develop.auto.run`, `develop.auto.strength.set`, `develop.hue.get`, `develop.mask.add`, `develop.mask.sky.set`, `develop.backdrop.smooth.run`, `develop.remove.run`, `develop.vibe.set`, `develop.vibe.run`, `develop.vibe.list`, `develop.vibe.remove`, `develop.look.run`, `develop.copy.open`, `develop.paste.run`, `develop.crop.toggle`, `develop.eyedropper.toggle`
- history: `history.undo`, `history.redo`
- auto/flight: `auto.runs.list`, `auto.runs.remove`, `flight.timeline.get`, `trace.run`
- models/settings/library: `models.list`, `models.download.run`, `settings.open`, `library.sync.run`, `library.overflow.run`
- hdr: `hdr.merge.run`, `hdr.merge.get`, `hdr.preview.run`, `hdr.output.render`, `hdr.mosaic.open`, `hdr.mosaic.get`, `hdr.mosaic.render`, `hdr.region.set`
- tasks: `task.cancel`

Which are offered to agents (`mcp: Some`): 34 (the tool name is the id with dots as underscores, `photo_flag_set`); 26 are `None`, so an agent cannot call them through the table (`command_run` is not a bypass: it takes only rows with an agent entry).
Kinds visible in the rows (candidates for the step 2 facts; not yet in the code): setters that return Ops (flag, label, caption, score, shortlist, tag, name, order, privacy, collection); self-recording setters that return Done (`develop.set`, `stack.set`, `stack.reset`, `history.*`); queries (`*.list`, `*.get`: `photo.removed.list`, `models.list`, `auto.runs.list`, `flight.timeline.get`, `develop.hue.get`, `hdr.merge.get`, `hdr.mosaic.get`, `develop.vibe.list`); long runs that spawn a task (`photo.export.run`, `develop.auto.run`, `library.sync.run`, `models.download.run`, `hdr.*.run/render`, `develop.remove.run`, `trace.run`); view-state toggles (`develop.crop.toggle`, `develop.eyedropper.toggle`, `develop.copy.open`, `settings.open`, `hdr.mosaic.open`).

## 3. Tauri handlers (place 2): 131

Registered in `main.rs`'s `generate_handler!` (one flat list). Called by the page with `invoke`. The "page uses" column is a text search for the handler's name in `ui/**/*.js`: `NO` means no use found there.
Nothing here is reachable from MCP or keys except through the page. Many are queries, some are view-state setters for the render thread, some are one-offs of start-up and shutdown.
What stands out:

- **Queries that the table could hold (`Run::Reply` rows): ** `photo_caption_get`, `tag_vocabulary`, `frames_tags`, `crop_hints`, `develop_peek`, `photo_shot_info`, `list_profiles`, `histogram` (also an MCP tool, `histogram_get`, hand-written), `command_list` (also an MCP tool), `mask_overlay_coverage`, `mask_thumb(s)`, `dev_overview`, `tasks_list`, `lightroom_running`, `claude_code_status`, `keymap_get`, `ui_location_get`, and most of the 38 in `library_cmds.rs` (below).
- **Duplicates of a table row by another door:** `command_list` (handler) and `command_list` (MCP tool) answer the same question; `set_params` (handler, a slider edit rendered on the render thread) and `develop.set` (row, writes the edit to the catalog) are two halves of one gesture; `library_new_stack`, `library_dissolve_stack` and `library_add_collection` are handlers named nowhere in `ui/` (candidates to delete; step 2 should check the tests).
- **Render-thread and window-thread view state (not decisions):** `set_viewport_rect`, `set_viewport_cutout`, `set_viewport_cursor`, `set_crop_tool`, `set_mask_overlay`, `set_mask_overlay_style`, `set_zoom_panes`, `set_window_title`, `winnow_page`, `winnow_release`, `fullview_release`, `open_preview`, `open_image`, `set_lens_correction`. These are not durable; they should stay out of the per-item table or be one kind row (the todo's "thumbnails and other high-volume work stay out").
- **Start-up, shutdown, splash:** `startup_error`, `quit_app`, `close_ready`, `build_info`, `splash_done`, `splash_shown`, `splash_progress`, `catalog_damage_get`, `catalog_damage_dismiss`.
- **Plumbing:** `log_events`, `ui_screen_report`, and the bus bridge's own `bus_publish` and `bus_request` (the page's door to everything in place 4).

### main.rs (49)

| handler | line | page uses | what it does |
|---|---|---|---|
| `set_viewport_rect` | 586 | yes | Where the viewport sits, in CSS pixels; a zero size hides it. Sent to the |
| `set_viewport_cutout` | 595 | yes | The command palette's rectangle (CSS pixels, like the viewport's), or nothing when it closes: |
| `open_preview` | 608 | yes | Progressive open, phase 1 (#128): paint the camera's embedded preview into |
| `winnow_page` | 681 | yes | Winnow: the page on screen is `paths` (frames nearest the cursor first). Hold their |
| `winnow_release` | 687 | yes | Winnow closed: drop the held previews. |
| `fullview_release` | 704 | yes | Full-view closed or moved to another photo: let go of the photo its full-resolution windows |
| `photo_caption_get` | 760 | yes | A photo's caption (#529), or null: what the Info card's caption field shows. Reads only. |
| `tag_vocabulary` | 754 | yes | The words the Tags card's "+" chip suggests (#691): each kind's vocabulary and the detector's |
| `frames_tags` | 729 | yes | The tags (hand corrections included) of some photos, by canonical path: what the palette's |
| `crop_hints` | 745 | yes | Where the eyes, faces and heads are in some photos, from the detections already stored (#758), |
| `wb_sample` | 696 | yes | The white balance eyedropper (#648): the Temp and Tint (Develop's units) that make the spot at |
| `winnow_points` | 712 | yes | Where each frame of the page zooms for a press at (`x`, `y`) (fractions) on `held`: |
| `develop_peek` | 722 | yes | A photo's stored edit, alone: one catalog read, so Develop can put it on the |
| `open_image` | 841 | yes | Open a photo in Develop. Async, so the ~800 ms raw decode runs on the wanted |
| `set_params` | 1653 | yes | A slider edit, rendered on the render thread. Answers once the frame is |
| `set_lens_correction` | 1674 | yes | Turn the open photo's lens correction on or off (#688): the viewport corrects with the photo's |
| `set_crop_tool` | 1704 | yes | Open or close the crop tool. Transient view state, not part of the saved |
| `set_mask_overlay` | 1751 | yes | Draw mask `which` of the photo red over it (counting from 1; 0 = none): what a mask selects, |
| `set_mask_overlay_style` | 1758 | yes | How the shown mask is drawn (#855): bit 1 the heat map instead of red, bit 2 the photo under |
| `mask_overlay_coverage` | 1765 | yes | What the shown mask selects, measured once on a small render of its alpha: `{ max, share }`, |
| `mask_thumbs` | 1776 | yes | The thumbnails of the masks the CPU cannot draw (a brightness or colour rule reads the photo's |
| `look_previews_start` | 1835 | yes | The look browser's pictures of a photo, made lazily for the Vibes card (#791, from #828 1b): |
| `look_previews_stop` | 1866 | yes | Stop a run of [`look_previews_start`] (the card was closed or the photo changed). Nothing if |
| `mask_thumb` | 1880 | yes | What mask `index` of `masks` really selects, drawn small for its card's thumbnail (#865): `{ |
| `mask_flatten` | 1888 | yes | Flatten (#934): mask `id` of the photo's `masks` baked into one stored raster (see |
| `set_zoom_panes` | 1732 | yes | Set the Develop zoom trail: the zoomed-out levels as context panes in a |
| `list_profiles` | 567 | yes | Every colour profile for a camera, for the picker. Waits for the DCP index |
| `photo_shot_info` | 555 | yes | The Info tab's Technical card: how the shot was taken (aperture, shutter, |
| `set_window_title` | 1689 | yes | Set the OS window title. |
| `set_viewport_cursor` | 309 | yes | Name the cursor shown over the photo. Cheap and idempotent — the UI calls it |
| `histogram` | 1935 | yes | 256-bucket RGB+luma histogram of the image as currently graded (the same |
| `startup_error` | 2308 | yes | The fatal startup error, if any — the UI polls this on load and, when set, |
| `quit_app` | 2409 | yes | Quit the app: the OK button on the startup-error dialog (there is nothing to |
| `close_ready` | 2364 | yes | The page's answer to `app://closing`: what it had not saved is saved. The window's close goes |
| `build_info` | 2448 | yes |  |
| `log_events` | 2427 | yes | The page's batched events for the event log (#818): a plain command, not a bus message, so a |
| `catalog_damage_get` | 2434 | yes | The note a damaged-and-rebuilt catalog left for the user (#87): the words to show and the |
| `catalog_damage_dismiss` | 2443 | yes | Dismiss the damage note for good. The damaged copy is never touched. |
| `lightroom_running` | 1960 | yes | Is Lightroom Classic running right now? |
| `ui_screen_report` | 2014 | yes | Publish which screen the UI is on, for the `screen_get` MCP tool. |
| `claude_code_status` | 2102 | yes | What the Advanced panel needs to label its button. |
| `claude_code_setup` | 2132 | yes | Register this executable as an MCP server with Claude Code, by adding one |
| `command_list` | 1916 | yes | Every command the app can run: id, label, key bindings, request schema (the |
| `keymap_get` | 2189 | yes | Persisted key-binding overrides, as a JSON object of {action: [keys]} — |
| `dev_settings_get` | 2196 | yes | Dev mode's settings for Settings > Advanced, with the folders they resolve |
| `dev_settings_save` | 2203 | yes | Save dev mode's settings and return the new view. `max_builds` is clamped |
| `dev_overview` | 2215 | yes | The dev tab's read of the dev store (see `devtools::overview`): read-only, |
| `ui_location_get` | 2246 | yes | Where the user was in the Library last time, as opaque JSON the front end |
| `tasks_list` | 2252 | yes | Every registered background task, for the tasks button/panel. |

### splash.rs (3)

| handler | line | page uses | what it does |
|---|---|---|---|
| `splash_done` | 113 | yes | The page's splash has finished and gone (ui/loading.js): the held work may start. |
| `splash_shown` | 333 | yes | The page has the splash's still in place (the inline script in #sl-loading): show the window. |
| `splash_progress` | 327 | yes | One poll for everything the splash shows about the launch (ui/loading.js asks every 250 ms |

### bus_bridge.rs (2)

| handler | line | page uses | what it does |
|---|---|---|---|
| `bus_publish` | 428 | yes | The JS UI publishing a message onto the bus (frontend → backend). Marked |
| `bus_request` | 455 | yes | The JS UI sending a request (`Bus.request`): hand it to its receiver and |

### timing.rs (9)

| handler | line | page uses | what it does |
|---|---|---|---|
| `timing_report` | 459 | yes | The UI's half of a request, sent when it has painted (`Bus.timing.painted`). |
| `long_frames_report` | 467 | yes | The page's long frames (#762), sent by `Bus.timing` about once a second while there are any. |
| `dev_long_frames` | 516 | yes | The web page's long frames since `since`, for the Efficiency tab; see |
| `inputs_report` | 475 | yes | The page's slow interactions (#762 O2b), sent by `Bus.timing` with the long frames. |
| `dev_inputs` | 527 | yes | The page's slow inputs since `since` and the share over 200 ms, for the Efficiency tab's |
| `dev_timings` | 493 | yes | The Efficiency tab's table and graph data for one command ("" = all) since |
| `dev_queues` | 505 | yes | How many messages were waiting in each queue since `since` (the Efficiency tab's "Waiting in |
| `dev_timings_clear` | 538 | yes | Delete every recorded timing ("Clear timings"). |
| `dev_timings_export` | 549 | yes | Write the window's requests to a CSV beside the store; returns its path. |

### flight_trace.rs (2)

| handler | line | page uses | what it does |
|---|---|---|---|
| `flight_traces_list` | 122 | yes | The Efficiency tab's Traces list (dev mode): the newest trace files, and whether the recorder |
| `flight_trace_now` | 128 | yes | "Write a trace now": the last 30 s of the ring, whatever came before. The new file's path. |

### ingest_cmds.rs (16)

| handler | line | page uses | what it does |
|---|---|---|---|
| `ingest_devices` | 29 | yes |  |
| `ingest_settings` | 34 | yes |  |
| `ingest_scan` | 42 | yes | Scan a card: group by time gap, then re-apply stored merges, names, and |
| `ingest_duplicates` | 158 | yes | The card files of `shots` that are already in the library (#795). The page asks after the |
| `ingest_rename_preview` | 845 | yes | The preview of a rename (#794): the names the files of `shots` would get, in capture order, |
| `ingest_skipped` | 286 | yes | The files on the card at `root` that an import leaves behind (#295): shown above the events |
| `ingest_importing` | 345 | yes |  |
| `ingest_merge` | 196 | yes |  |
| `ingest_split` | 216 | yes | Split an event before `filename`, so one shoot that the hour rule welded |
| `ingest_forget_edits` | 238 | yes | Undo manual merges/splits for one event. |
| `ingest_relink` | 261 | yes | Point an import record at a folder that has moved. The delete-from-card |
| `ingest_destination` | 292 | yes | Where a group would land, given its name and the folder template. |
| `ingest_import` | 698 | yes | Copy a group into the library, then record it. Each file is hashed as it |
| `ingest_delete_from_card` | 1067 | yes | Permanently remove a group's frames from the card. Refuses unless a verified |
| `ingest_delete_preview` | 1079 | yes | What a delete from the card would do right now, counted and NOT done (#132): the same refusals |
| `ingest_reveal` | 1184 | yes |  |

### library_cmds.rs (38)

| handler | line | page uses | what it does |
|---|---|---|---|
| `library_collections` | 65 | yes | The collections at the top of the library — the ones no other collection |
| `library_prints` | 175 | yes | The Print photos of the collections at `paths` (#871): `{path: [photo, ...]}`, a Locked |
| `folder_states` | 106 | yes | The folders Storylight looks in (Settings > Organize) and whether each is there now (#884, |
| `library_words_available` | 1407 | yes | Whether word search and the editable word list are on: the image-text model's text side is |
| `describe_words_get` | 1421 | yes |  |
| `describe_words_set` | 1428 | yes | Keep the person's tag-word list (checked first: the error says what is wrong). Tags are |
| `library_words_search` | 1498 | yes | The palette's search by words (see [`words_hits`]), as a job: reading every photo's stored |
| `library_grid` | 121 | yes | The photos of the collections at `paths` (#871): `{path: [[photo, file name], ...]}`; a Locked |
| `library_child_collections` | 226 | yes | The collections that sit directly inside `path`. |
| `library_describe` | 358 | yes |  |
| `library_scan` | 834 | yes | Read one collection and cluster it into groupings, applying any stored |
| `library_open` | 785 | yes | Open a collection from persisted state (the fast path). Empty vec when it has |
| `library_seed_sidecars` | 823 | yes | The first open's seed of flags, edits and captions from the folder's `.xmp` sidecars, run |
| `library_stacking_params` | 816 | yes | What the Similarity slider shows when a collection is opened: the value chosen for it, or the |
| `library_pause_background` | 32 | yes | "Stop doing things" / "carry on": the moment the user starts stacking, the UI |
| `library_flags` | 1237 | yes | All pick/reject flags for photos under a collection folder, keyed by |
| `library_labels` | 1247 | yes | The colour labels of the photos under a collection folder, keyed like [`library_flags`], as |
| `library_label_names` | 1256 | yes | The five colour labels as the catalog has them: slot, colour word and the user's name for it |
| `library_scores` | 1263 | yes | The hand scores of the photos under a collection folder, keyed like [`library_flags`], as the |
| `library_shortlist` | 1272 | yes | The photos on a collection's shortlist (#839): the canonical paths of the photos under the |
| `library_dims` | 1282 | yes | Stored display-oriented dimensions for photos under a collection folder, |
| `library_crops` | 1299 | yes | The photos under a collection folder whose develop edit changes their SHAPE (#880): `[left, |
| `library_brackets` | 1315 | yes | The exposure brackets among a collection's own photos, keyed by canonical |
| `library_search` | 1374 | yes | The command palette's "elsewhere" search (#528): up to `limit` catalog hits |
| `home_data` | 1722 | yes | What Welcome shows: a mix of collections shot recently, less recently and long ago (#919), by |
| `collection_image_counts` | 1963 | yes | Image count per collection for the whole catalog, counted **on disk** — the |
| `library_quality` | 1994 | yes | Queue the quality pass for a collection and return its task id at once (#45 |
| `library_exif` | 2162 | yes | EXIF pass (#EXIF-in-DB): read each frame's camera facts (make/model/serial/ |
| `library_exif_idle` | 2244 | yes | `library_exif_idle`: no collection is on screen any more (the Library was left); the paused |
| `library_image_stats` | 2257 | yes | Image-stats pass (#120 develop-state tags): store each frame's tone |
| `photo_analysis` | 3213 | yes | Everything measured or derived about one frame, grouped into sections (the |
| `library_undecodable` | 2645 | yes | Files the decoder has refused, as lowercased absolute paths -> reason. |
| `library_verify_failures` | 2658 | yes | Photos whose copy failed the background verify after an import (#565), as lowercased absolute |
| `library_verify_dismiss` | 2670 | yes | Dismiss a photo's failed-copy badge. The file is as it was; only the note goes. |
| `library_recycle_file` | 2681 | yes | Send one undecodable file to the Recycle Bin. |
| `library_new_stack` | 2278 | NO | Carve a set of frames into a new stack within the same collection. |
| `library_dissolve_stack` | 2307 | NO | Dissolve a manual stack back into automatic clustering. `files` identifies it |
| `library_add_collection` | 2334 | NO | Register an existing folder as a library collection, and every folder under it that holds |

### privacy.rs (5)

| handler | line | page uses | what it does |
|---|---|---|---|
| `collection_privacy_get` | 399 | yes |  |
| `collection_lock_set` | 418 | yes | Lock a collection with its own password, typed twice. The collection opens for the unlock |
| `collection_unlock` | 440 | yes | Open a locked collection (or the folder above it that owns the lock) for the unlock window. |
| `collection_relock` | 451 | yes | Lock it again now. |
| `collection_lock_clear` | 460 | yes | Take the lock off: asks the password once. No recovery exists for a forgotten one. |

### clipboard.rs (1)

| handler | line | page uses | what it does |
|---|---|---|---|
| `photo_clipboard_set` | 134 | yes | `photo_clipboard_set { path }`: copy the photo, with its edits, to the clipboard. Off the |

### fill.rs (5)

| handler | line | page uses | what it does |
|---|---|---|---|
| `rendered_fill_start` | 221 | yes | Queue a collection's missing renders (the UI calls this once the collection's stacks are in). |
| `rendered_have` | 228 | yes | Which of these photos have a render of their photo as it is now (the others are still the |
| `rendered_refresh` | 276 | yes | An edit settled on these photos (Develop saved): draw them again now. |
| `rendered_tile_from_develop` | 236 | yes | An edit settled on the photo Develop is showing (#699): read its tile off Develop's own |
| `develop_still` | 255 | yes | A still of the photo Develop shows, as a JPEG data URL (#718): while a panel is over Develop's |

### export.rs (1)

| handler | line | page uses | what it does |
|---|---|---|---|
| `photo_export_run` | 1260 | yes | Export these photos, each with its own edit, into the export folder setting, one after |

(The `what it does` text is each handler's first doc-comment line, cut at 95 characters; a blank means the handler has no doc comment. The `page uses` search is for the quoted name.)

## 4. MCP tools (place 3): 52

**Hand-written (18, `crates/mcp-proxy/tools.json` and `mcp.rs`):** `screen_get`, `collection_list`, `sheet_list`, `capture_time_list`, `sheet_get`, `crop_get`, `photo_search`, `stack_rank_get`, `histogram_get`, `frame_metrics_get`, `develop_get`, `frame_analysis_get`, `frame_list`, `frame_render`, `history_list`, `command_list`, `command_run`, `units_convert`.
Their schema is JSON in `tools.json`; their behaviour is a `match` arm in `mcp.rs` (the file is 6955 lines, half of it tests). They are the "MCP tools not generated from rows" of the todo. All are queries or renders (reads), except `command_run`, which calls a row.
Behaviours the hand-written path has and the table does not: the "heavy" set (`is_heavy`): tools that decode images run one at a time across sessions; per-photo tools default to the photo open in the app (`fill_current_photo`, #906); a cancellable `zz_wait_for_cancel` test tool; `listed_tools` rewrites some schemas on the fly.
**Generated from rows (34):** each row with `mcp: Some(Agent)`; named from the id; arguments translated from collection id and filenames to bus paths in `mcp.rs` (`tool == "command_run"` branch at line 349 and following).
**Not tools:** the dev tools are a separate server (`storylight-dev-mcp`, `crates/devtools`) and are not part of this app.

## 5. Bus request topics with receivers outside the table (place 4): 12

| topic | receiver | lane | called by |
|---|---|---|---|
| `log.add` | `ui_writes.rs` `handle` | the ui-writes lane (one lane, in order) | page (`EvLog`) |
| `recent.collection.add` | same | same | page |
| `recent.photo.add` | same | same | page |
| `location.set` | same | same | page |
| `keymap.set` | same | same | page (settings) |
| `develop.edit.set` | same | same | page (Develop, the draft of the edit) |
| `ingest.settings.set` | same | same | page |
| `ingest.name.set` | same | same | page |
| `stacking.ensure` | `stacking.rs:197` | its own receiver | internal (library) |
| `stack.reset.begin`, `stack.reset.finish` (`RESET_BEGIN`, `RESET_FINISH`) | `mutations/stack.rs:493` and `mutations/history.rs:814` (two lanes' halves) | the reset lane | the `stack.reset` row, internally |
| `stack.reset`, `stack.reset2` | `main.rs` 4295 and 4306 | test stand-ins | tests only |

Not requests but worth knowing: the page publishes `ui.heartbeat` (handled in `bus_bridge.rs` without a bus message) and receives `job.throttle.waiting/started`, `task/*`, `rendered/ready`, `health/sample` (the bridge's droppable and chore topics). These are events, not callables.
Of these, the eight `ui_writes` topics are real callables the table does not list: they are the persistence of the page's own state. `develop.edit.set` in particular is a Develop write that bypasses history by design (the draft; `develop.set` is the recorded one): step 2 must decide if it is a row.

## 6. Keys and the palette (place 5)

- Bindings that come from the table: `Binding{action,label,keys,params}` on rows: today `photo.flag.set` (p, x, u), `photo.label.set` (6 to 9), and the others in `commands/mod.rs`. The UI reads them through `command_list` and a persisted override (`keymap_get`, `keymap.set`).
- Keys the page handles itself (not from the table): 66 mentions of `keydown` in `ui/` (`analysis.js`, `bus.js`, `develop.js` (three), `drawer-layout.js` (two) and the rest). Step 2 should list each by key and the action it triggers; I did not enumerate them here, because many are text-field editing keys that are not commands.
- The palette: words in `ui/palette-words.js`, behaviour in `ui/palette.js`; it searches photos by tag (`frames_tags`, `photo_search` path) and also offers actions. Its action list is a third list of verbs.

## 7. Overlaps and gaps to settle in step 2

1. `command_list` exists twice (handler and MCP tool); `histogram` exists as a handler and as the MCP tool `histogram_get`; `develop_get` (MCP) overlaps `develop_peek` (handler).
2. `set_params` and `develop.set`, and `develop.edit.set`: three writes of one edit, each with a different history and thread behaviour.
3. 26 of 60 rows are not offered to agents; the todo's "each MCP tool generated from a row" means 18 tools to become rows, plus deciding for the 26 whether they should be offered.
4. 3 handlers have no page use (`library_new_stack`, `library_dissolve_stack`, `library_add_collection`): check, then delete or give a row.
5. 12 `#[tauri::command]` attributes are not in `generate_handler!` (5 in `window_thread_commands.rs`, 7 unclassified).
6. `menu` is empty on every row; no row has a place in a menu yet.
7. Order and waiting today live in the code, not in the rows: the ui-writes lane, the reset lane, the heavy-tool gate, the render thread, the `Run::Done` rows that write themselves. Step 2's facts have to name these (a lane id on the row is the obvious first one).
8. What I did not inventory: the dev tools server, `library` crate internal calls, and bus topics that are events and not requests.
