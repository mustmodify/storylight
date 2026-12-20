# Architecture: the shell (Tauri app, views, command surface)

Up: @ARCHITECTURE.md · Source: @app/src-tauri/src/main.rs, UI @ui/index.html,
@ui/main.js, @ui/library-base.js … @ui/home.js, @ui/develop.js

The shell is a **Tauri 2** app: a Rust `main` that opens one window with a
WebView2 UI, hosts the native GPU viewport inside it, and exposes the Rust core
to the UI as `#[tauri::command]` functions.

## No build step for the UI

The UI is plain HTML/JS in @ui/, embedded into the binary at compile time
(`frontendDist` in @app/src-tauri/tauri.conf.json). There is **no `tauri dev`,
no bundler, no framework**. Consequences:

- A UI-only change still needs `cargo build` to take effect.
- A rebuild fails with "Access is denied" while the app is running. Kill only
  the process id you recorded when you launched that process yourself, never by
  image name or a broad path match like `*\target\debug\*` (that also kills
  JW's app, and a force-kill skips the Exit handler that writes pending
  sidecars; @CONTRIBUTING.md section 3,
  @docs/incident-2026-08-08-appdata-and-review.md). If the exe holding the lock
  is JW's (the main checkout's `target\debug`), don't kill it: ask JW to close
  it. `scripts/build.ps1` asks an app built in your own checkout's `target\` to
  close its window and, if it is still open after 15 s, stops the build rather
  than killing it; it also stops that checkout's `storylight-mcp` relay
  outright, and leaves other checkouts' apps alone.
- Script order (@ui/index.html): `loading.js`, `score.js`, `sort.js`, `header-menus.js`, `bus.js`; then the store
  (`state/transforms.js`, `reconcile.js`, `restore.js`, `state.js`, `page.js`) and `nav.js`; then `main.js`, and after it
  `library-base.js`, `library-places.js`, `collection-scan.js`, `collection-open.js`, `stack-cards.js`, `stack-quality.js`, `stack-column.js`, `drawer-layout.js`, `frame-flags.js`, `frame-actions.js`, `open-photo.js`, `home.js` (the twelve files are what was `library.js`, split in #106 with no change in behaviour, loaded in this order), `cards.js`, `labels.js`, `reorder-list.js`, `collection-status.js`, `scores.js`, `shortlist.js`, `winnow.js`, `fullview.js`, `previewview.js`, `renderfill.js`,
  `marks.js`, `hdr.js`, `palette-words.js`, `palette.js`, `develop.js`, `paste.js`, `toolrow.js` (the shared tool row, #867), `libgrid.js` (the Library's Photos view, #871), `masks.js`, `vibes.js`, `analysis.js`
  and `devboard.js`. They are classic scripts that share one global scope (`$`, `esc`, `invoke`, `views`, `showView`,
  `SL`, helpers). Order matters: the store comes before `main.js` because timers and IPC replies ask it from the first
  moment.

## The views

Nine, toggled by `showView(name)` (@ui/main.js), which shows one `.view` section
and hides the others:

- **Home** (@ui/home.js `showHome`) — a screen-filling grid of square tiles.
- **Import** (@ui/main.js) — card detection and verified import.
- **Library** (@ui/library-base.js … @ui/open-photo.js: `stack-cards.js` the grid, `drawer-layout.js` and `stack-column.js` the stack drawer, `frame-flags.js` culling, `open-photo.js` the way into Develop) — collections → stacks, culling; the stack drawer, preview-view, full-view and
  winnow-view are levels and modes inside it, not views.
- **Develop** (@ui/main.js + @ui/develop.js) — the native viewport + Basic panel.
- **Analysis** (@ui/analysis.js) — per-photo measurements and tags.
- **Settings** (@ui/main.js) — the Settings tab, with the keymap editor.
- **HDR** (@ui/hdr.js) — the HDR merge screen; no tab, opened from a bracket's badge.
- **Export** (@ui/export.js) — the Export screen: destination, size and format, and whether the photos fit on the disk.
- **Dev** (@ui/devboard.js) — the developer board (dev mode only).

`showView` also **hides the native viewport** whenever you leave Develop (it is a
real window and would otherwise float over the page); it re-attaches on return.

## The viewport seam

This is the crux and is documented in depth in @docs/architecture/pipeline.md.
In the shell: `main` creates a Win32 child window (`create_viewport_child`) and
starts the render thread for it (@app/src-tauri/src/render.rs), which creates
the `Viewport` and is the only code that touches it. The viewport commands send
it messages: `set_viewport_rect`, `set_crop_tool` and `set_zoom_panes` are sent
and forgotten; `set_params`, `histogram` and `open_image`'s GPU half await a
reply without parking a thread, log a warning at 10 s and give up at 60 s. The
thread positions the child window to match the UI's `<div id="viewport">`
(converting CSS px by the window's DPI) and raises it to `HWND_TOP`, posting
the move (`SWP_ASYNCWINDOWPOS`) rather than sending it. It draws once per
batch of queued messages, applying only the latest slider edit, rectangle and
zoom in a batch, and reads the histogram only when nothing else is queued.

## The command surface

Everything the UI can ask Rust to do is a `#[tauri::command]` registered in
`main`'s `invoke_handler`. They fall into groups:

- **ingest_** (@app/src-tauri/src/ingest_cmds.rs) — devices, scan, import,
  split/merge, relink, delete-from-card, reveal, settings. (Thumbnails are not
  a command — see the `thumb://` scheme below.)
- **library_** and **home_** (@app/src-tauri/src/library_cmds.rs) — collections,
  grouping scan, stacks, new/add collection, flags, quality, EXIF, home data,
  recents, background pause.
- **viewport / develop** (@app/src-tauri/src/main.rs, drawing in
  @app/src-tauri/src/render.rs) — `set_viewport_rect`,
  `open_preview`/`open_image`, `set_params`, `set_crop_tool`, `histogram`
  (the live save of an edit is the `develop.set` (`step: false`) request, below). The decodes ahead of the open photo are not a command: the UI
  reports its position on the bus (`attention/set`) and the wanted list
  (@app/src-tauri/src/decodes.rs) follows it.
- **Every command is async** (`async fn` or `#[tauri::command(async)]`), because a plain command runs on the window's thread; the
  few that stay synchronous are listed with their reasons in @app/src-tauri/src/window_thread_commands.rs and a test fails on any
  other (CONTRIBUTING 6b).
- **app plumbing** (@app/src-tauri/src/main.rs) — window title/cursor, logging,
  build info, keymap (`keymap_get`), `tasks_list`, Claude Code
  setup, the UI's small catalog writes (`keymap.set`, `ui.location.set`,
  `recent.*.add`, `develop.set` (`step: false`), `ingest.settings.set`, `ingest.name.set`,
  `ui.log.add`: requests served in order on one lane,
  @app/src-tauri/src/ui_writes.rs), `bus_publish` and `bus_request` (@app/src-tauri/src/bus_bridge.rs, the UI's
  end of the message bus: publish is a broadcast, request queues a request for
  its one receiver; backend messages reach the UI as one `bus://message`
  event). Most user actions are such requests, served by the receivers in
  @app/src-tauri/src/commands/ (topics: @docs/design/messaging.md).

Not a Tauri command but also in-process: the MCP server
(@app/src-tauri/src/mcp.rs), served over a named pipe to the thin
`storylight-mcp` relay, using the app's own catalog handle.

Convention: commands return `Result<T, String>` (the UI shows the string on
error) or a plain value for infallible reads. Slow work (`import`, `quality`)
runs on `spawn_blocking` and streams progress via events (`ingest://progress`); a primary import returns at once and ends with `ingest://done` (#559).

## UI patterns worth knowing

- **Thumbnails** are plain `<img loading="lazy">` URLs on a custom `thumb://`
  scheme (the webview addresses it `http://thumb.localhost/?path=…&px=…`),
  served from the on-disk JPEG cache by an async URI-scheme handler in
  @app/src-tauri/src/main.rs (`thumb_response`). Cold generations are capped at
  4 concurrent; cache hits skip the permit. The handler closure runs on the
  Windows UI thread — it must only capture and hop to the async runtime, and
  every code path must call `responder.respond` exactly once.
- **Drag** (stacks and frame selections) is **pointer-event driven, not HTML5
  drag-and-drop** — Tauri installs a native file-drop target that swallows
  `dragstart`/`drop`. Images must carry `draggable="false"` /
  `-webkit-user-drag:none` or a native image drag preempts ours (this was a real
  bug). See @ui/frame-actions.js `wireStackDrag` / `wireFrameDrag`.
- **View state is one store**, `window.SL` (@ui/state/, design: @docs/design/view-state.md): what the screen shows
  (`view`) and the catalog data it shows (`data`) change only through named transformations, and renderers draw from
  it once per frame. The app opens on Home. Where the user was (collection, stack, level, photo) is saved as it
  changes (`ui.location.set`) and the Library restores it; the selection is not restored. Grouping/stack edits are not
  lost: they persist to the catalog as made (since #62).
