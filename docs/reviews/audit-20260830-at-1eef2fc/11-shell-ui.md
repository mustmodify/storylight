## Shell, window, startup and general UI (SHL)

This area covers the Tauri shell (`main.rs` setup, exit, the thumb:// protocol, the viewport child window), startup and the splash, the header (health pill, Tasks button), the Settings dialog and keymap editor, and the shared UI files (`main.js`, `loading.js`, `score.js`, `bus.js`, `index.html` CSS). Overall it works, but the window thread still waits on catalog work in two places: at startup and through the sync command allow-list. The UI also has a few state bugs that put the wrong thing on screen. Most of the remaining findings are stale comments, naming drift and dead code. Fix these first: **SHL-2** (a Home filler tile keeps the old pile context, so the arrows and the Develop tab open the wrong photo), **SHL-6** (a keymap capture left armed swallows keys and silently rebinds), **SHL-5** (one transient read failure permanently marks a good photo undecodable and offers to delete it) and **SHL-3** (catalog open runs on the window thread before first paint). SHL-1 is tracked as TODO #166(d) but is the most serious window-thread wait. Its cheapest fix, parsing sidecars before taking the writer, is not in that TODO.

### HIGH

**SHL-2 · Opening a Home filler tile keeps the previous pile's developContext: wrong Info card and title, arrows step the old pile, and the Develop tab reloads the old photo** — correctness · CONFIRMED · found by S05
- **Where:** `ui/library.js:4030` (also `ui/library.js:3109-3123`, `3168-3200`, `3221-3230`, `ui/analysis.js:86-89`, `ui/analysis.js:204-215`)
- **What:** `openInDevelop(path)` with no grouping leaves `developContext` as it was, and nothing else ever resets it. Develop then shows the filler photo, but the Info card, the "n of m" counter, the window title, the arrow keys, Esc, prefetch and the Analysis tab all act on the old pile's frame. Clicking the Develop tab runs `syncDevelopToContext`, which replaces the filler with the old frame.
- **Scenario:** Open a frame from pile P, go Home and click a filler tile showing photo F. Develop shows F, but the Info card and title name P's frame, and Right arrow opens P's next frame. Or go to Library and click the Develop tab: P's frame replaces F. Fillers are drawn from recent photos first, so an earlier context almost always exists. No data is lost, because edits key off `currentDevelopPath`.
- **Fix (recommendation):** In `openInDevelop`, set a one-frame context (`{collection:null, key:null, title:null, frames:[{path}], index:0}`) or null when no grouping is given. Make `syncDevelopToContext` do nothing when the context does not contain `currentDevelopPath`.
- **Verifier:** Both passes confirmed it. 4030 is the only caller without a grouping; `developContext` is written only at 3107/3113; analysis.js's Develop tab handler overrides main.js's. Prefetch also decodes the old pile's neighbours.

### MED

**SHL-3 · Catalog open, migrations and pruning run on the window thread inside setup, before the page can load** — main-thread · CONFIRMED · found by P04, U11, S02, S10, S15, P01, P06, U09 (×8)
- **Where:** `app/src-tauri/src/main.rs:1538` (also `main.rs:1506` setup closure, `crates/catalog/src/lib.rs:1048-1160` open_at / quick_check, `crates/catalog/src/schema.rs:46-57` checkpoint + whole-file copy, `lib.rs:1102-1126` ledger migration, `lib.rs:1143-1145` and `2795-2828` breadcrumb rebuild walk, `app/tauri.conf.json` no backgroundColor)
- **What:** Tauri 2.11.5 runs the setup closure on the event-loop thread after it creates the window. `Catalog::open_default` therefore runs on the window thread on every launch, against CONTRIBUTING §6b. That covers a full `PRAGMA quick_check`, the migration ladder with its whole-file `.pre-vN` copy, the one-shot ledger migration, and the breadcrumb walk on corruption recovery. Nothing paints until it returns, so the window shows WebView2's default white and then switches to the splash.
- **Scenario:** Every launch pays for quick_check: 113-135 ms warm on a 41 MB catalog (P04, synthetic), more cold. The first launch after a schema bump (frequent at v14) also copies the whole file and migrates. The ledger migration and the corruption rebuild can take seconds, long enough for Windows to show "Not Responding". The 500 ms "catalog open" `applog::perf` budget is the only measurement.
- **Fix (recommendation):** Open the catalog on a worker thread. Manage the catalog state behind a ready cell or event that catalog commands await, and keep `startup_error` working. Keep `create_viewport_child` on the window thread, since it needs the HWND parent. Set the window `backgroundColor` to the splash colour; that is a cheap win on its own.
- **Verifier:** Confirmed via tauri app.rs:1422-1426 / 2521-2531. One pass downgraded it from HIGH: the catalog is probably tens of MB, so the normal cost is tens to low hundreds of ms of longer white window. `prune_excluded_collections` is negligible (one SELECT) and should be dropped from the claim.

**SHL-5 · Any thumbnail failure, including a transient one, marks the file 'undecodable' permanently and offers to delete it** — error-handling · CONFIRMED · found by X04, X03, S14, P-C2 (×4)
- **Where:** `app/src-tauri/src/main.rs:1425` (also `main.rs:1400-1409`, `1416-1429`, `crates/catalog/src/lib.rs:1339-1370`, `crates/ingest/src/lib.rs:407-433`, `crates/library/src/lib.rs:281-289`, `crates/library/src/analysis.rs:281-285`, `ui/library.js:31-52`, `ui/library.js:98-150`, `app/src-tauri/src/library_cmds.rs:1586`)
- **What:** `thumb_response` treats every `thumbnail_cached` error as a permanent decode failure and records it whenever `is_file()` is true. That includes I/O errors: `looks_like_raw` maps any open or read failure to "corrupt raw header", and `image::open` passes io errors straight through. The record is keyed by path only, with no mtime or size, and only recycling the file clears it. Every later request returns 404 before trying a decode. In the same way, `cached_signature` writes an all-zero signature to the `.sig` cache when the thumbnail fails, so the frame is mis-grouped until the file changes. `analysis::measure` already uses the right rule: it marks a frame undecodable only if the file opens and its stamp is unchanged.
- **Scenario:** A sharing violation from antivirus or a backup tool, an offline OneDrive placeholder, a card or NAS read error, or an Explorer copy into an open collection fails once. From then on the photo shows the warning badge, Home hides it, a JPEG is described as "probably damaged", and the badge menu offers Delete…. Delete asks first and recycles, so it can be undone, except on volumes covered by SHL-11. A related bug: after a recycle, `decode_error` is set to `""`, and `decode_error()` still returns `Some("")`. A file restored from the Recycle Bin is therefore refused a thumbnail forever, with no badge.
- **Fix (recommendation):** Make `looks_like_raw` return `io::Result` and never record io-rooted failures. Record a decode error only under analysis.rs's rule, store the mtime and size with it, and re-probe when they change. Write the `.sig` only on success. Filter `""` in `decode_error()`, or store NULL.
- **Verifier:** Confirmed. Downgraded from HIGH because the app's own import is atomic (.tmp then rename), so the trigger needs an external writer or a flaky read. The "404s forever" claim is partly mitigated: if analysis later caches a 320 px thumbnail, the fast path serves it, but the badge and Delete offer remain.
- Also covers SHL-10.

**SHL-6 · A keymap capture left armed when Settings closes swallows every later keystroke and silently rebinds and persists an action** — correctness · CONFIRMED · found by U06, X06 (×2)
- **Where:** `ui/library.js:279` (also `ui/library.js:250`, `268-271`, `ui/main.js:1072` close handler, `ui/main.js:1187` Cancel, `ui/main.js:1212` Save)
- **What:** `keymapCapture` is cleared only by Escape or a successful bind. Closing Settings with Cancel, Save or the mouse leaves it armed. The capture-phase document keydown handler then calls `preventDefault` on every key in the app. A clashing key is refused and only logged. The first free key, including Tab or the letter of a Ctrl/Alt combo, becomes the binding and is saved through `keymap_set`.
- **Scenario:** Click "Pick" in Settings › Keyboard, then click Cancel. Later, typing a pile name does nothing. Pressing X is refused as a clash. The first free letter, e.g. "d", silently rebinds Pick, and P stops picking even after a restart.
- **Fix (recommendation):** Clear `keymapCapture` in the dialog's close handler and on blur of the capture button. Ignore events whose target is outside `#keymap-editor`. Refuse Tab and modifier combos.
- **Verifier:** Traced: cleared only at :287/:303; Cancel, Save and close never touch it; `openSettings` re-renders the stale "press a key…" state; Tab is not in the clash or modifier lists.

**SHL-7 · Health pill number vanishes at window widths 901-1050 px (font-size:0 is inherited by the pill)** — correctness · CONFIRMED · found by U22
- **Where:** `ui/index.html:73` (also `ui/index.html:63-72`, `99-111`, `1236-1238`)
- **What:** The narrow-window rule `#health-label { font-size: 0 }` is meant to hide only the words. But `#health-pill` and `#health-num` are inside the label and set no font-size, so they inherit 0 and the score disappears too. That is the opposite of what the comment beside the rule says.
- **Scenario:** With the window snapped to half of a 1920 px screen (960 CSS px), the header shows only an 8 px dot in an empty capsule. The "3.02 / 4" score is gone.
- **Fix (recommendation):** Give `#health-pill` an explicit `font-size: 13px`, or wrap the words in a span and hide only that span.
- **Verifier:** Confirmed. No other font-size rule applies to the pill; minWidth is 900, so the affected range is 900-1050 px, not 901-1050.

**SHL-8 · The keymap editor offers Next and Previous frame bindings that no handler reads; arrow keys are hard-coded** — correctness · CONFIRMED · found by U06
- **Where:** `ui/library.js:2487` (also `ui/library.js:193-194`, `2487-2492`, `3250-3251`, `ui/analysis.js:219-220`, `ui/library.js:2061`)
- **What:** `KEYMAP.next`/`prev` appear as rebindable in the editor, but no handler dispatches on them. The drawer, Develop and Analysis all compare `e.key` with the arrow keys directly. The drawer legend also hard-codes "P pick X reject U clear".
- **Scenario:** Rebind Next frame to J: the editor shows and saves J, but J does nothing and ArrowRight still advances. Rebind Pick to Q: the legend still says "P pick".
- **Fix (recommendation):** Route next/prev through `keyAction` in the drawer, Develop and Analysis handlers, or remove them from `KEYMAP_LABELS` until they work. Build the legend from `KEYMAP`.
- **Verifier:** Confirmed: no 'next'/'prev' branch in the drawer (2494-2510) or the grid (2522-2525); Develop and Analysis compare `e.key` directly.

**SHL-9 · Global shortcuts act through the open Settings dialog: only input and textarea are exempt** — ux · CONFIRMED · found by X06
- **Where:** `ui/library.js:3249` (also `ui/library.js:2483` drawer, `2520` grid, `ui/develop.js:1073`, `ui/analysis.js:218`, `ui/main.js:1066` showModal)
- **What:** No global keydown handler checks for an open modal or exempts select, button or contenteditable targets. With Settings open over another view, keys pressed on its controls drive the screen behind it, and `preventDefault` stops the control itself from working.
- **Scenario:** With the drawer open and then Settings, focus Save and press Enter: Enter is bound to "edit", so Save does not fire and a photo opens in Develop behind the dialog. P, X or U on a Settings button flag photos. Left or Right over Develop steps the photo behind.
- **Fix (recommendation):** One shared guard: return if `document.querySelector('dialog[open]')` is set, or if the target is input, textarea, select, button or `[contenteditable]`.
- **Verifier:** Mechanism confirmed, but one scenario is wrong: Down on a select does not step Develop; Left and Right do. The crop-aspect "r" example is a separate select-not-exempt issue in Develop, not a dialog issue. Escape in Settings likely also triggers backToGrouping or closeLoupe.

**SHL-11 · 'Recycle' permanently deletes, with no warning, on network shares and removable flash, while the UI promises Recycle Bin undo** — data-safety · CONFIRMED · found by P-C2
- **Where:** `app/src-tauri/src/library_cmds.rs:1609` (also `library_cmds.rs:1575-1590`, `ui/library.js:135-142`)
- **What:** `recycle()` calls `SHFileOperationW` with `FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT`. On a volume with no Recycle Bin (SMB/NAS shares, mapped drives, FAT/exFAT cards and sticks) the shell deletes permanently. `FOF_NOCONFIRMATION` suppresses its warning, and the call still reports success. The confirm dialog the user just accepted says "This can be undone from the Recycle Bin." This breaks SPEC N-4 ("delete = Recycle Bin, always").
- **Scenario:** A collection lives on `\\nas\photos` or an SD card. An undecodable-badged frame (possibly falsely, see SHL-5) → Delete… → Recycle. The original is destroyed with no undo.
- **Fix (recommendation):** Check `SHQueryRecycleBinW`/`GetDriveTypeW` first and refuse, or change the wording to "permanently delete", when there is no bin. At a minimum, add `FOF_WANTNUKEWARNING`.
- **Verifier:** Confirmed: the tree has no drive-type or bin check, though the card-delete path does warn. Severity was disputed between the two passes (HIGH vs MED). It is MED because the path is narrow (badge menu only, non-local volume) and the user did choose to delete.

**SHL-12 · An edit made in the 400 ms before closing depends on an IPC from pagehide during WebView2 teardown, and nothing intercepts the close** — data-safety · PLAUSIBLE · found by S02
- **Where:** `ui/develop.js:1608` (also `ui/develop.js:1573-1601`, `app/src-tauri/src/main.rs:1747-1771`, `main.rs:1021`)
- **What:** Hypothesis: the only flush on close is a fire-and-forget `develop_save` from pagehide/beforeunload. `develop_save` is a sync command serviced on the same window thread that is tearing the webview down, and Rust has no `CloseRequested`/`prevent_close` handling. If WebView2 drops that request, the last edit is likely lost. `set_params` renders every edit but never persists it. Imports, card deletes and MCP renders in flight also get no wait on close.
- **Scenario:** Drag Exposure, release and close within 400 ms. If pagehide doesn't fire or its request is cancelled, the photo reopens with the previous edit and the XMP sidecar never gets the change. Not verified in the app.
- **Fix (recommendation):** Handle `WindowEvent::CloseRequested`: prevent the close, emit "app://closing", let the UI await `flushDevelopSave` and in-flight writes (with a timeout), then close. Confirm with tools/ui-smoke.
- **Verifier:** Code shape confirmed: no CloseRequested anywhere; `develop_save` is sync. Whether WebView2 delivers the IPC on Close() cannot be settled without running the app.

**SHL-13 · SHFileOperationW receives the forward-slash catalog path and is MAX_PATH-limited (hypothesis: Recycle fails)** — correctness · PLAUSIBLE · found by P-C2
- **Where:** `app/src-tauri/src/library_cmds.rs:1602` (also `ui/library.js:100`, `ui/library.js:142`, `app/src-tauri/src/ingest_cmds.rs:415-418`)
- **What:** `recycle()` UTF-16-encodes the tile's pathkey (e.g. `E:/Photos/Shoot/IMG_1.CR3`) unchanged. The shell file-operation API expects backslashes and supports neither `\\?\` nor paths over MAX_PATH. If the shell rejects "/", Delete… likely fails with "shell error 124". `ingest_reveal` converts the separators; `recycle` does not.
- **Scenario:** Undecodable tile → Delete… → Recycle → "Could not recycle it: shell error 124". Any path over 259 characters fails regardless.
- **Fix (recommendation):** Convert to a native absolute path first (`std::path::absolute` or `pathkey::display`). Prefer `IFileOperation` with `SHCreateItemFromParsingName`, which also handles long paths.
- **Verifier:** Path flow confirmed (`is_file()` passes because Rust accepts "/"; `pathkey::display` is not called). Not run, so it is unproven whether the shell rejects "/".

### LOW

**SHL-14 · thumb_response runs blocking SQLite (read pool and writer mutex) on a tokio worker while holding a decode permit** — concurrency · CONFIRMED · found by U13, P04, S15, S14 (×4)
- **Where:** `app/src-tauri/src/main.rs:1426` (also `main.rs:1405-1407`, `crates/catalog/src/lib.rs:960-988`, `lib.rs:1164-1166`)
- **What:** `cat.decode_error()` (which waits on the read-pool Condvar) and `cat.set_decode_error()` (which waits on the writer Mutex) are called directly in the async fn, not in `spawn_blocking`. `set_decode_error` runs while the GPU decode permit is still held.
- **Scenario:** A collection open is seeding sidecars under the writer (seconds on a 4,000-frame folder) while four undecodable DNG tiles fail. Four tokio workers park on the mutex holding all four permits, so no other cold thumbnail starts until the commit, and other async commands on the runtime are delayed.
- **Fix (recommendation):** Move both calls into the existing `spawn_blocking` closures and drop the permit before recording.
- **Verifier:** Confirmed. LOW because it needs decode failures to overlap a long writer hold; the read-pool wait is normally microseconds.

**SHL-15 · Welcome vs Home: the tab says 'Welcome', the code and docs say 'home', and MCP reports 'welcome'** — naming-drift · CONFIRMED · found by R02, R03, R05, U22 (×4)
- **Where:** `ui/index.html:1222` (also `ui/main.js:418`, `ui/library.js:62`, `66`, `3443-4054`, `app/src-tauri/src/mcp.rs:39`, `crates/mcp-proxy/tools.json:3`, `app/src-tauri/src/library_cmds.rs:79`, `docs/app.md:61,73`, `docs/architecture/shell.md:31`, `STYLE.md:113`)
- **What:** The landing tab is labelled "Welcome". The view key, functions and docs say "home", some comments say "Welcome", and `deriveScreen` maps home to "welcome", which MCP describes as "'welcome' (Home)".
- **Scenario:** JW sees "Welcome", the docs say "Home", and an assistant gets "welcome (Home)". Grepping "welcome" misses the ~600-line implementation.
- **Fix (recommendation):** JW picks one name (it is user-facing); use it for the label, view key, MCP screen name and docs.
- **Verifier:** Mismatch confirmed exactly as described.

**SHL-16 · lightroom_running spawns tasklist.exe on every window focus** — perf · CONFIRMED · found by S02, P01, P06, P-C5 (×4)
- **Where:** `app/src-tauri/src/main.rs:1060` (also `main.rs:1052-1074`, `ui/main.js:1347`, `ui/main.js:1359-1360`, `main.rs:1042`, `main.rs:1610`)
- **What:** Every focus event starts `tasklist /FI ...` as a child process. The command is async, so the window thread is not blocked, but each call pays for process creation and Defender's scan at the moment the user returns to the app. The doc comment at main.rs:1042 also says "Storylight drains every 2 s", but the drain is woken by the bus, with a 2 s debounce and a 30 s backstop.
- **Scenario:** Alt-tabbing back 50-100 times a session: an estimated 100-300 ms of CPU per check, against about 1 ms for an in-process snapshot.
- **Fix (recommendation):** Use `CreateToolhelp32Snapshot` + `Process32NextW` (or sysinfo, already linked), and rate-limit to once every few seconds. Fix the drain wording.
- **Verifier:** Confirmed: spawn on every focus, async command; the drain comment is stale.
- Also covers SHL-44.

**SHL-17 · Stale or misleading comments and constants in main.rs** — style · CONFIRMED · found by U13, S15, R04 (×3)
- **Where:** `app/src-tauri/src/main.rs:1644` (also `main.rs:1-3`, `144-163`, `602`, `945`, `1042`, `1529-1532`, `1835`, `app/src-tauri/src/uistate.rs:6-8`)
- **What:** (1) :1644 says UI screen state is "served to `--mcp` processes over a named pipe"; `--mcp` is retired and MCP runs in-process. (2) :1-3 still says "Phase 0 shell". (3) CatalogState's doc sits on the `CATALOG` static, so the struct has none. (4) :602 logs a corrupt develop edit under the "xmp" bucket. (5) :945 "never fail a render" sits in a title command. (6) :1042 "drains every 2 s" is stale. (7) The simulated startup error hard-codes "understands v10"; CURRENT_VERSION is 14. (8) :1835 is missing a line continuation, so spaces land in the assert message.
- **Scenario:** A reader of :1644 looks for a pipe thread or a second consumer that does not exist.
- **Fix (recommendation):** Fix the text. Build the simulated message from `schema::CURRENT_VERSION`. Move the CatalogState doc onto the struct. Use a "develop" or "catalog" bucket at :602.
- **Verifier:** All eight items checked and confirmed.

**SHL-18 · No CSP while the backend trusts webview-supplied paths for reads, deletes and sidecar writes** — security · CONFIRMED · found by U22, U34, X05 (×3)
- **Where:** `app/src-tauri/tauri.conf.json:23` (also `tauri.conf.json:10`, `ui/index.html:3-6`, `app/src-tauri/capabilities/default.json:6`, `main.rs:1376-1430`, `ingest_cmds.rs:384-411`, `library_cmds.rs:1576-1590`, `bus_bridge.rs:106-113`, `mutations/flag.rs:41-56`)
- **What:** `csp` is null and `withGlobalTauri` is true. No XSS was found, so this is defence in depth, but the backend has no second line. thumb:// serves any image path, `ingest_delete_from_card` deletes whatever `shots` lists (checking only key and hash), `library_recycle_file` recycles any file, and `flag/set` writes sidecars next to arbitrary paths.
- **Scenario:** A future missed `esc()` on a card, lens or pile name lets a crafted string run script. That script calls `ingest_delete_from_card` with a valid key and hash and arbitrary paths, permanently deleting files.
- **Fix (recommendation):** Set a CSP (there are no inline scripts): `default-src 'self'; script-src 'self'; img-src 'self' http://thumb.localhost data: blob:; style-src 'self' 'unsafe-inline'; font-src 'self'; connect-src ipc: http://ipc.localhost`. Take deletion lists from the server's own rescan, and limit thumb:// and flag/set to registered collections and card roots.
- **Verifier:** Confirmed: the caller's `shots` go straight to `delete_from_card`. No XSS exists today.

**SHL-21 · A zero-size rectangle does not hide the viewport: it becomes a 1x1 window raised above the WebView, and the swapchain is reconfigured and redrawn** — correctness · CONFIRMED · found by U24, S05 (×2)
- **Where:** `app/src-tauri/src/render.rs:273` (also `render.rs:136-138`, `274`, `286`, `554-563`, `ui/main.js:374`, `ui/main.js:1230`)
- **What:** `Msg::Rect`'s doc says a zero size hides the viewport. In fact `place_window` clamps to 1x1 and calls `SetWindowPos(HWND_TOP, …, SWP_SHOWWINDOW)`. The swapchain is then resized to 1x1 and rendered twice (apply_batch plus the WM_SIZE redraw), and it is reconfigured again on return to Develop.
- **Scenario:** Leaving Develop for Library puts a 1 px viewport-coloured child at the top-left of the client area, above the page, and costs two swapchain configures and renders on every switch.
- **Fix (recommendation):** For w or h <= 0, use `SWP_HIDEWINDOW|SWP_ASYNCWINDOWPOS` and skip the resize and render. Keep the previous size so a replacement made while hidden is not 1x1. Then fix the doc.
- **Verifier:** Confirmed the clamp, HWND_TOP|SWP_SHOWWINDOW, the 1x1 resize and the WM_SIZE redraw.

**SHL-22 · The settings cog is titled 'Import settings', but the dialog now holds Keyboard, Develop, Claude Code and Developer mode** — naming-drift · CONFIRMED · found by U22, R02 (×2)
- **Where:** `ui/index.html:1235` (also `ui/index.html:1307`, `1352-1399`, `ui/main.js:544`, `ui/main.js:1050`)
- **What:** The cog's tooltip and the dialog's intro hint describe only import, but most sections are app-wide. In code, `settings` still means only the ingest settings.
- **Scenario:** A user looking for keyboard shortcuts or the Claude Code setup does not open "Import settings".
- **Fix (recommendation):** Retitle the cog "Settings", put the import hint under an "Import" sub-head, and rename `settings` to `importSettings`.
- **Verifier:** Confirmed; the dialog heading already says "Settings".

**SHL-23 · Dead functions, parameters and CSS left behind by retired features** — refactor · CONFIRMED · found by U22, R02 (×2)
- **Where:** `ui/index.html:602` (also `index.html:603-609` .home-switch, `633-637` .style-framed, `544-548` .home-tile .tag, `564-568` .home-pile .cnt, `974-979` pile-grew, `795` .frame-panel header, `823` .frame-hint, `508-509` .control.soon, `1135-1137` .snip .decode-warn, `497`/`503` undefined `var(--fg)`; `ui/main.js:387`; `ui/score.js:66`; `ui/loading.js:295`; `ui/library.js:3582-3585`, `3797`; `STYLE.md:24`)
- **What:** The CSS for the style switcher, framed style, tile count tags, the pile-grew pulse, the frame-panel header, "soon" rows and snip decode badges remains, with no emitter. `collectionTile`'s `style` parameter is always "mosaic". The geo button uses an undefined `--fg`. `SLScore.textColor` and `SLLoading.fail` are unused, and STYLE.md still lists `.home-tile .tag`.
- **Scenario:** A builder restyling Welcome edits `.home-switch` or `.style-framed` and sees no effect.
- **Fix (recommendation):** Delete the listed rules and helpers, drop the `style` parameter, replace `var(--fg)` with `var(--text)`, and update STYLE.md.
- **Verifier:** Confirmed dead, with two corrections. The base `.frame-panel` rules (791-794) are live, because the loupe renders the panel. `activeViewName` is called from tools/ui-smoke (see SHL-63).

**SHL-26 · Comments misstate which thread runs the work: 'load_rgb_image on the main thread' and 'a *sync* command'** — docs-drift · CONFIRMED · found by R03
- **Where:** `app/src-tauri/src/main.rs:610` (also `app/src-tauri/src/render.rs:97`, `app/src-tauri/src/library_cmds.rs:1182`)
- **What:** main.rs:610-613 says `load_rgb_image` runs on the main thread; it runs on the render thread. library_cmds.rs:1182-1183 calls `collection_image_counts` a sync command; it is `#[tauri::command(async)]`, and its own inline comment says so.
- **Scenario:** A reviewer checking §6b either files a false violation or takes "main thread" as precedent.
- **Fix (recommendation):** Change the comments to "on the render thread" and "an async command, so the directory reads stay off the window thread".
- **Verifier:** Both mismatches confirmed.

**SHL-27 · The UI renders only one level of subsections; to_text and the Section type allow any depth** — correctness · CONFIRMED · found by U19
- **Where:** `ui/analysis.js:108` (also `crates/library/src/presenter.rs:8`, `96`, `290`)
- **What:** `Section.subsections` is `Vec<Section>`, and `to_text` recurses through any depth, but `analysisSubHtml` ignores a subsection's own subsections. This breaks the module's promise that a new section is "a change here only".
- **Scenario:** A presenter adds Face 1 › Light / Sharpness. MCP text shows them; the Analysis view silently drops them.
- **Fix (recommendation):** Make `analysisSubHtml` recurse, or encode the depth limit in the type.
- **Verifier:** Confirmed. Latent: today's presenters go one level deep.

**SHL-28 · UI memory kept for the whole session: bus.js stringifies every payload, and groupingsCache and thumbVersions never shrink** — resource · CONFIRMED · found by X07
- **Where:** `ui/bus.js:343` (also `ui/bus.js:174-175`, `236-238`, `app/src-tauri/src/mutations/pile.rs:79`, `130`, `ui/library.js:493`, `ui/main.js:58`)
- **What:** The message panel's subscriber runs from page load, even while the panel is closed. It calls `JSON.stringify` on every payload, including pile replies that carry full groupings, and keeps 500 of them. `groupingsCache` and `thumbVersions` are never trimmed.
- **Scenario:** On an 1,800-frame collection, each pile edit's reply is about 360 KB (estimated): a few ms of stringify per edit and up to tens of MB kept per session. Browsing 100 big collections keeps about 70 MB in `groupingsCache` (estimated).
- **Fix (recommendation):** Keep payload references and stringify only while the panel is open, truncating large payloads. Make `groupingsCache` a small LRU.
- **Verifier:** Confirmed the subscriber, the 500 cap and the never-deleted maps. Byte sizes are unmeasured.

**SHL-29 · CSS comments narrate history ("used to", "before the fix", "the old gradient", dated EXPERIMENT)** — comment-rule · CONFIRMED · found by U22
- **Where:** `ui/index.html:32` (also `index.html:52-54`, `77-81`, `276-281`, `652`, `885-886`, `955-963`, `1147-1148`, `1157-1158`)
- **What:** Many style comments tell the history of past bugs and changes, against the comments-describe-current-only rule.
- **Scenario:** "Measured before the fix…", "used to set the whole app's minimum width", "the old gradient", "(JW asked for it back)", "EXPERIMENT (2026-08-09, JW)" on the now-settled drawer, "168 KB … became 15.7 KB".
- **Fix (recommendation):** Keep only the current reason in each comment; move the history to commit messages.
- **Verifier:** All quoted lines confirmed verbatim.

**SHL-30 · Comments that contradict the current CSS/DOM** — docs-drift · CONFIRMED · found by U22
- **Where:** `ui/index.html:677` (also `index.html:57-60`, `36`, `96-98`, `134`, `293-295`, `652-654`, `1171`, `1281-1282`)
- **What:** Several comments describe layouts that no longer exist: fixed 176 px tracks (now `minmax(240px,1fr)`), a header breadcrumb (gone), "four tabs" (there are five), pill text colour (the code sets the dot and border), `.bad` "most often" a DNG (every DNG goes to `.unsupported`), "~80%" scale (the code uses 0.9), "width is fixed" (min-width only), the Info card "under the histogram", and the splash "only while loading" (it holds at least 5 s).
- **Scenario:** A builder who trusts these comments reasons about the wrong layout.
- **Fix (recommendation):** Rewrite each comment to describe the current rule, or delete it.
- **Verifier:** All nine confirmed.

**SHL-31 · The pile drawer has three names (drawer, loupe, stack), and 'loupe' also means the 100% crop tool** — naming-drift · CONFIRMED · found by R05
- **Where:** `ui/library.js:2051` (also `ui/library.js:2050-2063`, `2069`, `README.md:107`, `STYLE.md:40`, `STYLE.md:97`, `crates/mcp-proxy/tools.json` get_crop, `app/src-tauri/src/mcp.rs:39`)
- **What:** Docs say "drawer", the CSS and JS say `.stack-loupe`/`closeLoupe`, the close button says "Close the stack", and MCP reports "stack". Meanwhile `get_crop` calls itself "a loupe" in the photographic, 100%-crop sense.
- **Scenario:** "Open the loupe" could mean the drawer or `get_crop`.
- **Fix (recommendation):** Use "drawer" everywhere (`.pile-drawer`, `closeDrawer`, MCP screen "pile") and reserve "loupe" for 100% magnification.
- **Verifier:** The three-way naming is confirmed as described.

**SHL-32 · Unhandled invoke rejections leave screens stuck or module state wrong** — error-handling · CONFIRMED · found by X06
- **Where:** `ui/library.js:435` (also `ui/main.js:1195-1204`, `745-752`, `795-803`, `826-832`, `859-868`, `1380`, `ui/library.js:2992`, `1519`)
- **What:** Several awaited invokes have no catch. `renderLibraryRoot` leaves "Reading library…" forever if `library_collections` rejects. Settings-save assigns `settings` before `ingest_save_settings` succeeds. Forget, split, merge, rename, pile/name and reveal failures show nothing. All of these reach only the unhandledrejection log.
- **Scenario:** With the catalog busy or locked, clicking Library shows "Reading library…" indefinitely, with no message and no retry.
- **Fix (recommendation):** Wrap these calls in try/catch with a visible message. In settings-save, assign `settings` only after the save succeeds.
- **Verifier:** Confirmed every listed site; the callers don't catch either.

**SHL-33 · Splash health gate stops the animation on disk space or VRAM pressure, which the animation doesn't use** — ux · CONFIRMED · found by U33
- **Where:** `ui/loading.js:243` (also `app/src-tauri/src/health.rs:133`)
- **What:** The splash gates on `payload.score` = `gate_min()`, the worst of CPU, memory, storage and GPU. The metrics crate itself says that score is not a dispatch-gate rule, and the animation never touches disk.
- **Scenario:** With the catalog disk 5% free on a 256 GB drive, storage scores 0.67, below the 1.5 floor, so the splash goes still on every launch on an idle 12-core machine.
- **Fix (recommendation):** Gate on worst(processor, memory, gpu) from `payload.health`, or add a "ui" score.
- **Verifier:** Confirmed, including the 0.67 arithmetic.

**SHL-34 · Resizing during a still splash (gated or reduced-motion) blanks it to black** — correctness · CONFIRMED · found by U33
- **Where:** `ui/loading.js:58` (also `ui/loading.js:62`, `230-232`, `299`)
- **What:** `resize()` sets the canvas size, which clears an alpha:false context to black. Only the animation loop redraws, and in the still modes the loop is not running.
- **Scenario:** With reduced motion on, maximise the window during the splash: the field turns flat black behind the wordmark.
- **Fix (recommendation):** At the end of `resize()`, call `drawMode()` when `raf` is 0 and the splash is not done.
- **Verifier:** Confirmed.

**SHL-35 · The Tasks button spinner restarts every 250 ms and never completes a turn** — ux · CONFIRMED · found by P02, P-C5 (×2)
- **Where:** `ui/main.js:1273` (also `ui/main.js:1305-1308`, `ui/index.html:931-934`, `app/src-tauri/src/tasks.rs:26-27`)
- **What:** `renderTasksButton` replaces `innerHTML` on every `tasks://changed` event. Those arrive up to every 250 ms, so `span.spin` is re-created each time and its 0.9 s animation restarts from 0°.
- **Scenario:** During any scan or analysis, the spinner jerks back after about 100° four times a second, and the button is laid out again each time.
- **Fix (recommendation):** Build the spinner once, update only the count's text, and toggle the spinner only when the running count changes between 0 and 1 or more.
- **Verifier:** Confirmed: 250 ms pacing against a 0.9 s animation.
- Also covers SHL-42.

**SHL-36 · The boot sequence has no error handling and makes home_data wait on ingest_settings** — error-handling · CONFIRMED · found by S02
- **Where:** `ui/main.js:1381` (also `ui/main.js:1047-1049`, `1366-1371`, `ui/index.html:1211`)
- **What:** Boot runs `await loadSettings()` with no catch before `showHome()`, the only path that calls `SLLoading.finish`. Home doesn't use settings, so the await only adds a round trip before `home_data`. The fatal-error OK button sits inside an `aria-hidden` overlay and is never focused.
- **Scenario:** If the settings read fails, the user sees a 14 s splash and then an unrendered Home, with no error shown.
- **Fix (recommendation):** Call `showHome()` first and load settings in parallel inside try/catch, calling `SLLoading.finish` and showing the error on failure. In `showError`, remove `aria-hidden` and focus OK.
- **Verifier:** Confirmed.

**SHL-37 · slog's try/catch cannot catch an async invoke rejection; a failing log_ui can feed unhandledrejection back into slog** — error-handling · CONFIRMED · found by U23
- **Where:** `ui/main.js:147` (also `ui/main.js:154-157`)
- **What:** `try { invoke("log_ui", …) } catch` never sees a Promise rejection. A rejection reaches the unhandledrejection handler, which calls `slog` again.
- **Scenario:** If `log_ui` rejects persistently (IPC torn down at shutdown or reload), this likely becomes a self-sustaining loop of rejected calls (hypothesis, not observed).
- **Fix (recommendation):** `invoke("log_ui", { level, msg }).catch(() => {})`.
- **Verifier:** The code shape is confirmed; the loop is a hypothesis. `askUser` already uses `.catch`.

**SHL-38 · Stale or wrong references in main.js comments** — naming-drift · CONFIRMED · found by U23
- **Where:** `ui/main.js:405` (also `ui/main.js:1`, `62`, `92`, `163-164`, `410`, `419-420`, `app/src-tauri/src/main.rs:1076`)
- **What:** The comments name the retired `--mcp` pipe, wrong counts ("eleven sites", "~13 call sites"), the wrong file (`flyAnimationsReady` lives in main.js), a wrong header ("import + develop"), a "temporal dead zone" that is really an undeclared name, and, in main.rs:1076, a `reportScreen()` function that does not exist (the report is a 500 ms ticker).
- **Scenario:** A reader tracing the screen report or the fly-animation gate is sent to the wrong place.
- **Fix (recommendation):** Rewrite the comments to describe the current state; drop the counts.
- **Verifier:** Confirmed. The "bus-driven Tasks button" wording is phrased as a future possibility, so that item is weak.

**SHL-39 · main.js holds the whole Import screen and the Settings dialog, not just shell code** — refactor · CONFIRMED · found by U23
- **Where:** `ui/main.js:539` (also `ui/main.js:539-1216`, `1045-1216`, `docs/architecture/shell.md:32`)
- **What:** About 680 of main.js's 1384 lines are the Import view and the Settings dialog. Generic globals (`render`, `scan`, `groups`, `settings`, `selected`, `device`) share the classic-script global scope with library.js and develop.js.
- **Scenario:** A later `function render()` or `let settings` in another file would collide.
- **Fix (recommendation):** Move the code to `ui/import.js` and `ui/settings.js`, and rename the globals (`renderImport`, `scanCard`, `importGroups`, `importSettings`).
- **Verifier:** Confirmed; maintainability risk only, with no current clash.

**SHL-40 · score.js comments describe a linear 0-175 degree hue map; the code is piecewise to 172, and A scores paint green, not teal** — style · CONFIRMED · found by U33
- **Where:** `ui/score.js:21` (also `ui/score.js:9-10`, `47`)
- **What:** The comments say linear and clamped at 175, but the anchors are piecewise to 172. Teal is anchored at 4.3, so the A band (3.5-4.0) maps to hue 145-162, which is green, while `Score::band` and the README call A teal.
- **Scenario:** A 3.6 (A) pill paints hue ~148, close to a 3.2 B's ~135.
- **Fix (recommendation):** Fix the comments. If A should read teal, add an anchor near [3.5, ~165].
- **Verifier:** Confirmed against metrics/src/lib.rs:99,430.

**SHL-41 · The KEYMAP comment says no settings panel is wired to it, but the keymap editor exists below it** — docs-drift · CONFIRMED · found by P-C1
- **Where:** `ui/library.js:186` (also `ui/library.js:224-273`)
- **What:** Lines 185-187 say rebinding is devtools-only, "a future UI tomorrow", but the Settings editor (#110) is 40 lines below.
- **Scenario:** A reader may build a second editor.
- **Fix (recommendation):** Describe the current mechanism: overrides are merged at startup, and the Settings editor calls `setKeyBinding`.
- **Verifier:** Confirmed.

**SHL-43 · The screen-report ticker polls every 500 ms for the app's whole life, and its comment describes the retired pipe design** — refactor · CONFIRMED · found by P-C5
- **Where:** `ui/main.js:433` (also `ui/main.js:405`, `app/src-tauri/src/main.rs:1644`, `app/src-tauri/src/mcp.rs:45`)
- **What:** `deriveScreen` runs on `setInterval(500)` forever so that `current_screen_type` can read a cell, a tool used a few times a session. The comments at main.js:405 and main.rs:1644-1646 describe a `--mcp` pipe thread that no longer exists.
- **Scenario:** 120 timer wakeups a minute on an idle app; a builder looks for a pipe thread that does not exist.
- **Fix (recommendation):** Make `current_screen_type` a bus request answered by `deriveScreen`, or report the screen from `showView` and the open setters, then delete the interval. Fix both comments. (The comment overlaps SHL-17 item 1 and SHL-38.)
- **Verifier:** Confirmed. The per-tick cost is tiny and Chromium throttles minimised timers, so the stale comments are the main problem.

**SHL-46 · The fatal-startup splash keeps its full-window canvas animating until OK is clicked** — perf · CONFIRMED · found by P-C5
- **Where:** `ui/loading.js:277` (also `ui/loading.js:198`, `254`)
- **What:** `showError` stops the status and safety timers but not the animation loop, so a canvas of up to 2.6 MP keeps redrawing at display refresh while the error waits.
- **Scenario:** A newer-schema catalog triggers the error and the user walks away: an estimated 5-15% of a core plus GPU fill, indefinitely.
- **Fix (recommendation):** In `showError`, call `cancelAnimationFrame(raf)` and draw one static frame.
- **Verifier:** Confirmed the missing cancel; the CPU estimate was not verified.

**SHL-47 · Settings dialog defaults are wrong for an amateur: blank library root, developer-mode section with an error line, and no validation on Save** — ux · CONFIRMED · found by P-C6
- **Where:** `ui/index.html:1311` (also `crates/ingest/src/lib.rs:1148`, `ui/main.js:927-929`, `1143-1153`, `1195-1204`, `app/src-tauri/src/devtools.rs:127-131`)
- **What:** `library_root` defaults to blank, so the first Import fails into an alert plus the Settings modal. The Developer mode block shows on every install, and on a release build it carries a "not inside a git checkout" problem line even with dev mode off. Save does no validation: a blank gap saves 0 (every frame becomes its own event), and a non-existent root is accepted.
- **Scenario:** A new user sees a builder-only section with an error-like message. After clearing the gap field, the next card scan shows hundreds of one-photo events.
- **Fix (recommendation):** Default the root to Pictures\Storylight, or prompt on first run. Hide the dev block unless the exe is in a checkout or dev mode is on, and show its problem text only when dev mode is on. Clamp the gap and check the root on Save. Use `askUser` instead of `alert`.
- **Verifier:** Confirmed. The claim that `alert()` does not block under the dialog plugin is plausible but was not verified.

**SHL-49 · MCP pipe server starts before mutations::init, against the comment that says receivers come first** — sequencing · PLAUSIBLE · found by S02, S11 (×2)
- **Where:** `app/src-tauri/src/main.rs:1654` (also `main.rs:1656-1658`)
- **What:** `serve_pipe` is spawned before `mutations::init`, whose comment says receivers must be registered "before anything can send one". A relay already waiting might send a flag, pile or undo call into that gap and get "nothing receives 'flag/set'".
- **Scenario:** Claude Code's relay is waiting while the app starts and replays a queued `update_frame`. The window is microseconds wide.
- **Fix (recommendation):** Move `mutations::init(catalog.clone())` above the `serve_pipe` spawn.
- **Verifier:** The order is confirmed, but the race was not shown to be reachable (the relay must connect, handshake and call first). The fix is a trivial reorder.

**SHL-50 · thumb:// cold decodes share one FIFO 4-permit queue with no priority or cancellation; Welcome's off-DOM validation fills it ahead of visible tiles** — sequencing · PLAUSIBLE · found by S14
- **Where:** `app/src-tauri/src/main.rs:1414` (also `app/src-tauri/src/tasks.rs:344-353`, `ui/library.js:3542-3547`, `3610-3616`, `3711-3740`, `3964-3976`)
- **What:** Cold thumbnails wait FIFO on a plain `Semaphore(4)`, and a spawned task runs to completion after its `<img>` has gone. Welcome's eager off-DOM validation could queue ahead of the tiles the user goes to look at next.
- **Scenario:** If many Welcome images are cold (e.g. after a cache sweep or an interrupted grouping), the next collection's covers likely wait behind them.
- **Fix (recommendation):** Give requests a priority (visible vs probe), drop queued requests the UI no longer wants with a navigation generation token, and validate Welcome images lazily.
- **Verifier:** DISPUTED magnitude: the mechanism is real, but the 11 s scenario does not hold. Welcome lists only opened collections, whose thumbnails grouping has already cached at 320 px, so a queue forms only after a sweep or an interrupted grouping.

**SHL-51 · Placeholder shimmer animates background-position, which the compositor cannot run (repaints every pending tile every frame)** — perf · PLAUSIBLE · found by U22
- **Where:** `ui/index.html:289`
- **What:** `.thumb.ph` runs an infinite background-position animation, which Chromium cannot composite. It likely restyles and repaints every placeholder each frame.
- **Scenario:** In a cold 500-frame collection, 60-100 placeholders animate for tens of seconds. Estimated 1-3 ms of main-thread work per frame, competing with scroll and drag.
- **Fix (recommendation):** Use a compositor-friendly animation (an opacity pulse), and measure in DevTools before and after.
- **Verifier:** The property choice is confirmed (a reduced-motion opt-out exists); the cost is unmeasured.

**SHL-52 · A panic inside viewport_wndproc aborts the whole app (no catch_unwind at the extern "system" boundary)** — error-handling · PLAUSIBLE · found by P-C4
- **Where:** `app/src-tauri/src/main.rs:326` (also `main.rs:301-324`, `376-380`)
- **What:** The WNDPROC calls `app.emit` and `try_state` with no `catch_unwind`. Since Rust 1.81, a panic there aborts the process, skipping the sidecar flush and the backup.
- **Scenario:** If a Tauri internal panics (e.g. a lock poisoned by an earlier panic) while the pointer moves over the photo, the process aborts instead of losing one event.
- **Fix (recommendation):** Wrap the body in `catch_unwind(AssertUnwindSafe(..))`, log the panic and fall back to `DefWindowProcW`, as the render thread does.
- **Verifier:** The missing guard is confirmed (render.rs:334/470 and main.rs:137 have one); no concrete panic source was traced.

**SHL-53 · Nothing stops when the window is minimised or hidden: no visibility or minimise handling anywhere** — perf · PLAUSIBLE · found by P-C5
- **Where:** `app/src-tauri/src/main.rs:1750` (also `app/src-tauri/src/health.rs:130`, `ui/main.js:211`, `ui/main.js:433`, `ui/library.js:3864`, `app/src-tauri/src/library_cmds.rs:693`, `app/src-tauri/tauri.conf.json:11`)
- **What:** No code handles minimise or `visibilitychange`, and wry never calls `SetIsVisible(false)` on minimise. The page is therefore probably never marked hidden, so the health ticks, the screen ticker, the Welcome slideshows and scan-progress re-renders keep running.
- **Scenario:** Minimised during an import: roughly 300+ renderer wakeups a minute with nothing to show, more during a scan (estimated). WebView2 also keeps its working sets.
- **Fix (recommendation):** On minimise and restore, call `SetIsVisible` via `with_webview` and lower the memory target. Add one JS `visibilitychange` handler that pauses the tickers, slideshows and partial renders. Skip the health emit while minimised.
- **Verifier:** The absence of handling is confirmed. It is unverified whether WebView2 throttles a minimised host anyway. The per-wakeup work is trivial, so LOW.

### NIT

**SHL-54 · Dead code and duplicated handlers in the assigned UI files** — style · CONFIRMED · found by U33, S15 (×2)
- **Where:** `ui/loading.js:67` (also `ui/loading.js:10-11`, `65`, `295`, `ui/score.js:60-64`, `ui/analysis.js:211-214`, `ui/main.js:443`)
- **What:** In loading.js, `reveal` is written but never read, `gather` and `REST.presence` are unused, `SLLoading.fail` has no callers, and the header points at a TODO that has moved (#137). `SLScore.textColor` is unused. analysis.js reassigns `tabs.develop.onclick` and silently replaces main.js's handler.
- **Scenario:** Someone edits main.js:443 to change the Develop tab and nothing happens.
- **Fix (recommendation):** Delete the dead items. Move `syncDevelopToContext` into the single main.js tab handler. Reference TODO #137.
- **Verifier:** All confirmed; analysis.js loads last and wins.

**SHL-55 · sync_commands.rs is named like sidecar or sync code but holds the window-thread command allow-list** — naming-drift · CONFIRMED · found by S04
- **Where:** `app/src-tauri/src/sync_commands.rs:1`
- **What:** The module is the allow-list of synchronous window-thread commands, but "sync" reads as sidecar or Lightroom sync.
- **Scenario:** A builder looking for the XMP write-behind opens it, and one adding a sync command may miss it.
- **Fix (recommendation):** Rename to `window_thread_commands.rs`.
- **Verifier:** Confirmed; cosmetic.

**SHL-56 · The dialog-permission test detects only single-name destructures of window.__TAURI__.dialog** — test-gap · CONFIRMED · found by U25
- **Where:** `app/src-tauri/src/ui_dialogs.rs:52` (also `ui/main.js:3`)
- **What:** `const { open, save } = window.__TAURI__.dialog` matches neither single-name pattern, so `save` would go unchecked against the capability.
- **Scenario:** main.js:3 gains `save` and the capability later narrows: the test passes and `save()` fails at runtime.
- **Fix (recommendation):** Parse the destructure list and check each name.
- **Verifier:** Confirmed; accurate today.

**SHL-57 · Split, duplicated and orphaned CSS rules and comments** — style · CONFIRMED · found by U22
- **Where:** `ui/index.html:737` (also `index.html:717`, `800/807`, `801/809`, `61/82`, `856-871`, `872`, `1108-1109`, `1250` vs `ui/main.js:221`, `1236` vs `ui/main.js:206`)
- **What:** Several selectors are declared twice with the later one overriding (`.stack` cursor, `.frame-grid figure/img`, `header nav`). The `.scan-*` rules are split by unrelated rules, comments sit away from their rules, and the red-notice and health tooltip text is duplicated between HTML and JS.
- **Scenario:** Editing the first `.stack` cursor rule has no effect.
- **Fix (recommendation):** Merge the duplicates, move comments next to their rules, and leave the HTML text empty where JS sets it.
- **Verifier:** All confirmed.

**SHL-58 · User-facing UI breaks STYLE conventions: a TODO number in a tooltip, prompt()/alert() dialogs, inline styles** — style · CONFIRMED · found by U07
- **Where:** `ui/library.js:1466` (also `ui/library.js:1467`, `1471-1472`, `2057`, `2059`, `2571`, `2577`, `2591`, `2593`, `2710`)
- **What:** The Auto-advance tooltip ends "(#83)". New-collection uses native `prompt()` and `alert()`. Inline `style=` appears in collection and stack markup.
- **Scenario:** Users see a tracker number, and the name box looks unlike every other dialog.
- **Fix (recommendation):** Drop "(#83)", use a small `<dialog>` form and the app's own notices, and move the styles to classes.
- **Verifier:** Confirmed; `alert` works via the dialog plugin. Style only.

**SHL-59 · setKeyBinding: odd override loop and a read-modify-write that can lose a binding** — style · CONFIRMED · found by U06
- **Where:** `ui/library.js:208` (also `ui/library.js:216-218`)
- **What:** The loop just builds `{[action]: keys}`. The `keymap_get` then `keymap_set` pair can lose a write if two calls overlap, and rebinding to the default still saves an override.
- **Scenario:** Two quick rebinds may persist only the second.
- **Fix (recommendation):** Diff `KEYMAP` against a frozen `DEFAULT_KEYMAP` and write that diff, with no read.
- **Verifier:** Confirmed; the overlap is unlikely from the editor UI.

**SHL-60 · Health pill leaves the dropdown and tooltip stale when the score becomes unreadable** — correctness · CONFIRMED · found by U23
- **Where:** `ui/main.js:192` (also `ui/main.js:198-209`)
- **What:** The null-score branch returns before the dropdown and tooltip refresh.
- **Scenario:** An open dropdown keeps the previous tick's rows while the pill shows a dash.
- **Fix (recommendation):** Refresh the dropdown and tooltip before the early return.
- **Verifier:** Confirmed.

**SHL-61 · Header dropdowns and banners don't follow STYLE.md's patterns** — style · CONFIRMED · found by U23
- **Where:** `ui/main.js:334` (also `STYLE.md:81`, `STYLE.md:88-91`, `ui/main.js:328-342`, `851-853`, `901-902`, `980-990`)
- **What:** The health dropdown uses a document click handler plus `stopPropagation` and Escape, while the tasks panel uses pointerdown with no Escape. STYLE.md prescribes the same pointerdown click-away for both. `#merge-bar` uses inline cssText with no z tier, and visibility is toggled with `style.display` rather than `hidden`.
- **Scenario:** The two header dropdowns close differently.
- **Fix (recommendation):** Use the same pointerdown click-away and Escape for both, move `#merge-bar` to CSS, and toggle `hidden`.
- **Verifier:** Confirmed.

**SHL-62 · Comments narrate history (comment rule)** — comment-rule · CONFIRMED · found by U23
- **Where:** `ui/main.js:394` (also `ui/main.js:17-20`, `39-42`, `81-82`, `313-314`)
- **What:** Comments describe past behaviour: "This used to also leave Develop", the breadcrumb that "shoved" the panel, "works exactly as before", "went ahead without asking", "was drawn UNDER it".
- **Scenario:** These break the comments-describe-current-only rule.
- **Fix (recommendation):** Reduce each to the current rule.
- **Verifier:** Confirmed as quoted.

**SHL-63 · Dead and duplicated helpers in main.js** — style · PLAUSIBLE · found by U23
- **Where:** `ui/main.js:455` (also `ui/main.js:255-262`, `396-401`, `416`, `464-466`, `1161`, `1378`, `ui/library.js:3275-3283`)
- **What:** `prettyDate` duplicates `dayPart`/`timePart` but throws on "". A doc comment sits above the wrong function. The "older build" guards cannot fire in the same exe. Mouse button 3 is suppressed in two places. The `max_builds` limit of 3 is a repeated magic number.
- **Scenario:** Maintenance only.
- **Fix (recommendation):** Define `prettyDate` via the helpers, move the comment, drop the impossible guards and the duplicate listener, and have `deriveScreen` use `activeViewName()`.
- **Verifier:** DISPUTED on the lead claim: `activeViewName()` is not dead (tools/ui-smoke calls it). The rest holds.

### Already tracked, still true

- **SHL-1 · Window-thread commands wait on the catalog write lock, which sidecar seeding holds for seconds** (HIGH, main-thread): TODO #166(d). CONFIRMED by both passes, and the exposure is wider than stated. `seed_dir_from_sidecars` (`crates/catalog/src/lib.rs:2601`) parses every sidecar before its freshness check, so it holds the writer on every `library_open`, not just the first. Sync commands such as `record_recent_photo`, `record_recent_collection`, `develop_save` and `ui_location_set` then block the window thread on it, for an estimated 0.5-2.6 s warm per ~1300 sidecars. #166(d) plans to make these commands async but does not mention the lock. The highest-leverage fix is to parse outside the lock and take `writer()` only for the UPSERTs. That fix relates to CODE-REVIEW-FINDINGS #21. Found by S03, U10, X04, U33, U06 (×5).
- **SHL-4 · Single-instance lock is released before the exit flush and catalog backup, so a relaunch runs two instances on one catalog** (MED, sequencing): TODO #88 (backups). CONFIRMED. The single-instance plugin releases its mutex on `RunEvent::Exit` before Storylight's `drain_sidecars` and `VACUUM INTO` run. A relaunch in that gap starts a full second instance, with two sidecar drainers, a duplicate MCP pipe, and on a schema bump a pre-vN copy that may miss WAL pages. Found by P04, U13, S02, S15, X01, P01 (×6).
- **SHL-19 · Splash holds at least 5 s on every launch and cycles status text that doesn't reflect real progress** (LOW, ux): deliberate per commit 6bc194e and the loading-screen note in TODO-2026-08-29, but not in DECISIONS-TO-REVIEW. CONFIRMED. The hold is JW's taste call and should be logged in DECISIONS-TO-REVIEW. The status line steps on a 900 ms timer and says "Ready" at 2.7 s whether or not anything is ready. Found by S02, U33, P06 (×3).
- **SHL-20 · The thumbnail cache sweep is called a low-priority chore but runs at normal priority, once per launch** (LOW, sequencing): TODO #91 (done, "unverified in the app"). CONFIRMED. The thread at `main.rs:1472` never calls `lower_current_thread_priority`, unlike `dcp::warm_index`, and docs/app.md:551 still says "never evicts". The cost is overstated, because Windows `DirEntry::metadata` comes from the FindNextFile data. Also covers SHL-45 and SHL-48. Found by S02, S14, P-C5, P-C6 (×4).
- **SHL-25 · main.rs holds six unrelated jobs (Win32 viewport, decode cache + Develop commands, DevelopEdit, Claude Code setup, thumb:// protocol, sidecar drain); header still says 'Phase 0 shell'** (LOW, refactor): partly TODO #102 / CODE-REVIEW-FINDINGS #35 (DevelopEdit placement) and #36 / TODO #103 (sidecar writer placement). CONFIRMED. The proposed split is develop_cmds.rs, viewport.rs, claude_setup.rs, thumbs.rs and sidecars.rs, with `AppState` renamed to `RenderState`. Found by R01.
