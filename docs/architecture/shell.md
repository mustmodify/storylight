# Architecture: the shell (Tauri app, views, command surface)

Up: @ARCHITECTURE.md · Source: @app/src-tauri/src/main.rs, UI @ui/index.html,
@ui/main.js, @ui/library.js, @ui/develop.js

The shell is a **Tauri 2** app: a Rust `main` that opens one window with a
WebView2 UI, hosts the native GPU viewport inside it, and exposes the Rust core
to the UI as `#[tauri::command]` functions.

## No build step for the UI

The UI is plain HTML/JS in @ui/, embedded into the binary at compile time
(`frontendDist` in @app/src-tauri/tauri.conf.json). There is **no `tauri dev`,
no bundler, no framework**. Consequences:

- A UI-only change still needs `cargo build` to take effect.
- A rebuild fails with "Access is denied" while the app is running — kill it
  first (`taskkill //F //IM storylight.exe`).
- `library.js` and `develop.js` load after `main.js` and share its globals
  (`$`, `esc`, `invoke`, `views`, `showView`, helpers). Order matters.

## The views

Four, toggled by `showView(name)` (@ui/main.js), which shows one `.view` section
and hides the others:

- **Home** (@ui/library.js `showHome`) — a screen-filling grid of square tiles.
- **Import** (@ui/main.js) — card detection and verified import.
- **Library** (@ui/library.js) — collections → groupings, culling.
- **Develop** (@ui/main.js + @ui/develop.js) — the native viewport + Basic panel.

`showView` also **hides the native viewport** whenever you leave Develop (it is a
real window and would otherwise float over the page); it re-attaches on return.

## The viewport seam

This is the crux and is documented in depth in @docs/architecture/pipeline.md.
In the shell: `main` creates a Win32 child window (`create_viewport_child`) and
stores its HWND in `AppState`. `set_viewport_rect` positions it to match the UI's
`<div id="viewport">` (converting CSS px by the window scale factor) and raises
it to `HWND_TOP`. The `Viewport` lives behind a `Mutex` in `AppState`.

## The command surface

Everything the UI can ask Rust to do is a `#[tauri::command]` registered in
`main`'s `invoke_handler`. They fall into groups:

- **ingest_** (@app/src-tauri/src/ingest_cmds.rs) — devices, scan, import,
  split/merge, delete-from-card, thumbnails, settings.
- **library_** and **home_** (@app/src-tauri/src/library_cmds.rs) — collections,
  grouping scan, piles, new/add collection, quality, home data, recents.
- **viewport / develop** (@app/src-tauri/src/main.rs) — `set_viewport_rect`,
  `open_image`, `set_params`.

Convention: commands return `Result<T, String>` (the UI shows the string on
error) or a plain value for infallible reads. Slow work (`import`, `quality`)
runs on `spawn_blocking` and streams progress via events (`ingest://progress`).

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
  bug). See @ui/library.js `wireStackDrag` / `wireFrameDrag`.
- **State is in memory.** Reopening the app returns to Home; the open collection,
  selection, and grouping edits-in-progress are not restored.
