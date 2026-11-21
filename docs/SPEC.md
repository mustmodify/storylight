# Storylight — Specification & Technical Requirements

*A configurable raw photo editor and library manager for Windows, built for the amateur photographer: fast, easy basics, with fine-grained control one drill-down away.*

**Status:** Draft v0.5 · **Owner:** JW · **Date:** 2026-08-08

*Built so far: [docs/app.md](app.md). Terminology: **Library** is the UI module; **catalog** is the data store.*

---

## 1. Vision & Scope

Reproduce the parts of Lightroom Classic that actually get used — Library and Develop — with a different center of gravity: **the amateur photographer's workflow**. Basic tasks (import, cull, tone, HDR merge, export) should be faster and easier than in Lightroom; depth is never removed, just kept out of the way until asked for.

Four deliberate upgrades over Adobe:

1. **Progressive disclosure everywhere.** Every automatic behavior — auto-tone starting points, one-click HDR merge, auto-straighten, AI masks — sets visible, overridable values, never hidden state. Each panel shows its simple surface by default; advanced controls live in a drawer, in tabs, etc.; those elements remember their state for that collection / image for at least two months. Nothing is a black box.
2. **HDR merging with real control when you open the drawer** (alignment, deghosting, per-region source selection, weighting, and output format are all user-visible knobs).
3. **Configurability as an architectural principle** — hotkeys, menus, panels, and themes are data, not code.
4. **Claude as a first-class input method, from outside the app** — over Storylight's MCP server, not an in-app chat panel (JW, 2026-09-12, item 120: "no chat panel in storylight"). For edits ("make her less orange" resolves to a subject mask plus temperature/saturation moves, one undoable step) and for library work ("select two shots from this group focusing on her hair and eyes").

### In scope
- Non-destructive raw develop (exposure → dehaze, vibrance, saturation, tone curves, white balance)
- Crop / rotate / straighten / perspective
- Full masking suite: brush, linear/radial gradients, luminance range, color range, AI subject/sky/background — with add/subtract/intersect/invert combinations
- HDR bracket merge (raw-domain and exposure-fusion modes)
- Library: catalog, import, folders, collections, smart collections, ratings/flags/labels, search
- Export pipeline with pluggable destinations (folders, Google Photos, Immich, WebDAV, custom command)
- Claude control of edits and culling over MCP (no in-app chat panel)
- Configurable hotkeys, menus, command palette

### Explicitly out of scope
- Map, Book, Slideshow, Print, Web modules (per requirements — never used)
- Cloud sync / mobile app
- Tethered capture (possible later; not v1)
- Video

---

## 2. Architecture Decision: Local Web Server vs Compiled Desktop

The question asked. Three honest options, then the recommendation. (This section, §3's stack table, §2's verdict and the rest of this file were
written as an AI's answer to JW's brief, not as a record of what he decided; the tags below say which is which.)

### Who decided what (the tags, #446)

Rule (Tech Lead, 2026-10-11): a line is tagged **JW** only where a source shows him saying it, with his words and a date; **accepted by JW** only
where his words are a yes to a proposal ("ok", "yes merge", "plan and go!"); everything else is **AI-proposed, not confirmed**, with no guessing
upward. JW can change any tag. The sources were searched in docs/, the todo store and `git log`; git authorship is no evidence (every session
commits as JW).

| Part of the SPEC | Tag | Source |
|---|---|---|
| §1 principle 4, §10 A-10.1: Claude drives Storylight from outside over MCP, no in-app chat panel | **JW** (2026-09-12) | "no chat panel in storylight" (item 120, todo #444) |
| §10 and the MCP tools: what the user can do, Claude can do; tools cover culling, editing, measuring, masking | **JW** (2026-09-20) | item 174, quoted in README ("culling and editing", "and measuring", "and probably masking") |
| §9 the command registry (every action a Command; MCP tools generated from it) | **accepted by JW** (2026-09-05) | "love it. Let's do it" (todo #526, commands-and-ops.md) |
| §14 Licensing: Storylight stays GPLv3-or-later | **accepted by JW** (2026-08-30) | "gplv3 is fine" (docs/DECISIONS.md, "The build and the repo") |
| §9 C-9.1 default keymap that mirrors Lightroom Classic | AI-proposed, not confirmed | no JW quote found |
| §2 the verdict (Option C, the hybrid shell) and §3's stack table (Tauri, Svelte, wgpu, lcms2, linear Rec.2020, SQLite, ONNX/SAM 2, ...) | AI-proposed, not confirmed | built mostly as proposed, but no yes found; §3's note lists where the build differs |
| §5 L-5.6 the 500k-image scale target | AI-proposed, not confirmed | no JW quote found |
| §1 to §8, §11 to §13, §15, §16, everything not listed above | AI-proposed, not confirmed | no dated JW source found in docs/, the todos or git log |

A line that has only the AI tag is the honest state, not a defect. When JW states or accepts one, change its row (his words, the date, the source).

### Option A — Pure web app served from a local server (UI runs in your browser)

A native backend process (does all the image work) serving a UI at `http://localhost:port`, opened in Chrome/Edge.

**Pros**
- Fastest UI development by a wide margin: hot reload, CSS, DevTools, the entire React/Svelte ecosystem. Configurable menus/themes are nearly free in web tech.
- Free bonus: edit from a laptop or tablet on your LAN by pointing a browser at the desktop's IP. Nothing else on this list gives you that.
- The backend is native anyway, so decode/GPU work is unaffected.

**Cons**
- **The browser owns your keyboard.** Ctrl+W closes your session, Ctrl+T/N/L are taken, F-keys are contested. For a hotkey-driven app — your stated priority — this is close to a deal-breaker. Workarounds (PWA "install", kiosk mode) only partially recover keys.
- **Color management is the browser's, not yours.** Browsers convert everything through their own pipeline; ICC control is coarse, 10-bit output is unreliable, and HDR canvas support (Rec.2100 canvases in Chromium) is still uneven. For an app whose flagship feature is HDR merge, not being able to reliably *display* HDR is painful.
- Every preview frame crosses a process/socket boundary (GPU → CPU → websocket/HTTP → browser → GPU). Fine at fit-view resolution, but it's latency and CPU you pay on every slider tick.
- No shell integration: real file dialogs, drag-out to Explorer, "Show in Explorer", taskbar/jump lists — all hacks or missing.
- Two processes to babysit; port conflicts; a Chrome update can break you on its schedule, not yours.

### Option B — Fully compiled native desktop

You said "WinForms" — flagging first: **WinForms is the wrong native framework** for this. It's GDI+-based (no GPU compositing), predates per-monitor DPI, and styling it is misery. Native done right means WPF, WinUI 3, Qt, Avalonia, or Rust (egui/Slint).

**Pros**
- Direct DirectX/Vulkan swapchain: zero-copy GPU pipeline from demosaic to screen. **True 10-bit and HDR output (scRGB / HDR10) on HDR monitors** — the only option where displaying your HDR merges properly is a solved problem.
- Full ICC/color pipeline control end to end.
- Real menus, native dialogs, shell integration, app-global hotkeys with zero conflicts.
- One process, one .exe, no server, no browser.

**Cons**
- UI iteration is slower everywhere. Configurable menus, themable panels, and a command palette are all hand-built instead of being CSS + JSON.
- Smaller ecosystem for rich, customizable UI chrome; WinUI 3 in particular has sharp edges and thin community answers.
- Every hour spent fighting XAML/Qt layout is an hour not spent on the image pipeline.

### Option C — Hybrid: web UI inside a native shell, native GPU viewport (RECOMMENDED)

**Tauri 2**: a Rust core (catalog, raw decode, wgpu compute pipeline, exports) in-process with a WebView2-based UI (Svelte/React). Critically, the **image viewport is not rendered by the webview** — it's a native wgpu surface (child HWND / shared DXGI texture) composited into the window, with the web UI drawn around and over it.

**Why this wins**
- Web-tech UI where configurability lives (menus, hotkey editor, panels, themes) → Option A's development speed.
- It's *your* window: all keyboard shortcuts are yours, no browser chrome, no server process, single installer. WebView2 ships with Windows 11, so the installer is ~15 MB, not Electron's 150 MB.
- The native viewport sidesteps the webview's color limitations entirely: the image is presented on a DirectX swapchain with scRGB/HDR10 output and full ICC handling → Option B's display fidelity exactly where it matters, which is the one rectangle showing the photo.
- Rust core is in-process — no serialization boundary for the hot path.

**Costs (stated honestly)**
- The native-viewport-inside-webview seam is the hardest engineering in the shell: input routing, per-monitor DPI, and drawing mask handles/crop overlays *over* the native surface (solved by rendering overlays in the wgpu layer itself, or a transparent webview region on top). Budget real time for this.
- Two languages (Rust + TypeScript). Given the core must be native regardless, this is nearly unavoidable in every option.

**Verdict:** Option C. If you'd rather trade UI velocity for a simpler single-technology build, Option B with **Rust + Slint** or **C++/Qt** (the darktable/RawTherapee lineage) is the fallback. Option A is only right if LAN/tablet editing becomes a must-have — and even then, C can later grow a read-only web remote.

---

## 3. Technology Stack

*Target design, partly superseded: the UI is plain JS (`ui/*.js`), not Svelte/TypeScript, and the crates are `pipeline`, `ingest`, `catalog`, `library`, `metrics`, `bus`, `cli`, `mcp-proxy`. See @ARCHITECTURE.md for what is built.*

| Layer | Choice | Notes |
|---|---|---|
| Shell | Tauri 2 (WebView2) | Single window, custom chrome, no server |
| UI | Svelte 5 + TypeScript | React acceptable; Svelte is lighter for panel-heavy UIs |
| Core | Rust | One crate workspace: `core`, `pipeline`, `catalog`, `merge`, `ai`, `export` |
| GPU | wgpu (WGSL compute + render) | DX12 backend on Windows; portable if ever needed. *Status: only DX12, in a Win32 window, is built; documented as tested on one GPU, an RTX 2060 (@docs/design/color-profiles.md). See @README.md, "Engineering standards".* |
| Raw decode | **rawler** (Rust-native), LibRaw via FFI as fallback | rawler covers most Bayer/X-Trans; LibRaw catches stragglers |
| Demosaic | Port AMaZE / RCD to WGSL | Reference implementations in RawTherapee/darktable (GPL — see §14) |
| Lens corrections | lensfun database + own GPU warp | Distortion, vignette, CA |
| Color | lcms2 (ICC) + fixed scene-referred working space (linear Rec.2020) | Display transform per-monitor ICC; HDR via scRGB swapchain |
| Metadata | exiv2 FFI (or `nom-exif`) + XMP sidecars | **Sidecars in LR-compatible XMP** → ratings/labels interop |
| Catalog | SQLite (rusqlite, WAL mode) | One `.slcat` file + previews cache dir |
| AI masks | ONNX Runtime (DirectML EP) + SAM 2 / MobileSAM, sky-seg model | GPU-accelerated on any DX12 device, no CUDA required |
| AI control | Claude Code (or any MCP client) over Storylight's MCP server; no in-app chat panel (JW, 2026-09-12) | One tool per command, generated from the command registry (`command_list`, `command_run`) |
| HDR merge | Own code (see §8), OpenCV only if alignment demands it | This is the differentiator — owned end to end |

---

## 4. Image Pipeline

Non-destructive, scene-referred, GPU-resident.

```
raw file ─ decode ─ black/white level ─ (HDR merge point) ─ demosaic ─ lens corr
  ─ white balance ─ exposure/tone ─ tone curve ─ color (vib/sat/HSL) ─ dehaze
  ─ local adjustments (per mask) ─ output transform (display or export)
```

**Requirements**
- P-4.1 All working-image math in linear float16/float32 on GPU; no 8-bit intermediates.
- P-4.2 Edits are an ordered parameter set stored in catalog + XMP sidecar; original files never modified.
- P-4.3 Full edit history with named snapshots and virtual copies (LR "versions").
- P-4.4 Slider-to-screen latency: **≤ 50 ms at fit view, ≤ 120 ms at 1:1** on a 45 MP raw (mid-range DX12 GPU). Achieved via proxy pyramid: edit at viewport resolution, full-res only on export/1:1. *Status: built as a pyramid of the working image (half the resolution of a raw's visible frame), evaluated once per screen pixel (no resized copy is edited), with a full-resolution window for a Bayer raw once a pane enlarges the working image, unless the 24 MP window cap leaves no room; the full-size render on export is not built (TODO #84). Details: @docs/architecture/pipeline.md, "Working at the size you see".*
- P-4.5 Preview cache: embedded-jpeg instant previews on import; standard previews built in background.
- P-4.6 CPU fallback exists but only needs to be correct, not fast. *Status: not yet met for the edits. Only the demosaic, the colour profile and the default look have CPU versions, and the one fallback is Windows' software DX12 adapter (WARP). Details: @docs/architecture/pipeline.md, "Working at the size you see".*

**Develop controls (v1)** — Basic panel: WB temp/tint + eyedropper; Exposure, Contrast, Highlights, Shadows, Whites, Blacks; Texture, Clarity, Dehaze; Vibrance, Saturation. Tone curve: parametric + point curve, per-channel RGB. Geometry: crop with aspect presets, rotate/straighten (with auto-level), perspective upright, flip. HSL panel and sharpening/denoise are v1.5.

---

## 5. Library & Catalog

- L-5.1 SQLite catalog; folders reflect disk truth (watched via `ReadDirectoryChangesW`); moves/renames done in-app update both.
- L-5.2 Import modes: **add in place**, copy, move; filename templating; optional second-copy backup on import.
- L-5.3 Ratings (0–5), pick/reject flags, color labels, keywords with hierarchy — all written to XMP sidecars so Lightroom/darktable/Ansel can read them (and vice versa on import).
- L-5.4 Collections and smart collections (query DSL over rating/date/camera/lens/ISO/keyword/filename, AND/OR trees).
- L-5.5 Filmstrip + grid + compare (2-up) + survey views; instant filtering by any metadata facet.
- L-5.6 Scale target: 500k images per catalog; grid scroll stays 60 fps via virtualized thumbnails.
- L-5.7 Crash safety: SQLite WAL, sidecar write-through, catalog backup on close (rotating N copies).
- L-5.8 Duplicate detection on import (content hash of raw data, not filename).
- L-5.9a **Two levels of grouping — deliberately different things.** An **event** is a whole shoot: the unit you name once and import once ("Asheville Oak Chorus Concert"). It is detected purely by capture-time gaps at hour scale (default 1 hour), because a shoot has pauses — you stop between songs, walk to a new spot, wait for the light — and none of those should become separate imports. A **scene** is a subdivision *within* an already-imported event, used for culling and contact sheets, detected at minute scale plus visual similarity. Import screen shows events; the library splits events into scenes. Never share one threshold between them.
- L-5.9b **Scene/group clustering (auto-stacking)**: group shots into scenes using capture-time gap clustering plus visual-embedding similarity (CLIP-family model — MobileCLIP/SigLIP — via ONNX/DirectML on thumbnails; cosine similarity, agglomerative clustering constrained to time neighborhoods), with a perceptual-hash pass inside each scene for near-duplicate stacks. One user-facing "scene similarity" threshold; groups become stacks. Embeddings are computed at import, cached in the catalog, and reused by the culling assistant (A-10.7). Fully local — no cloud calls.
- L-5.10 **Import screen** (built): detect cards by `DCIM`, group into events by hour-scale capture-time gap, show each with a large date heading, a sample of frames spread across the event's *duration*, an editable name, and a live destination path from the folder template. Copy preserves modification times, hashes every file as it comes off the card, checks each copy's size and header before it is published, then (a setting, on by default) verifies the copies from the library drive in a background job, and records the result. Delete-from-card is offered only after a verified import of exactly that content, with the destination confirmed present. Events can be merged, split, named, and reset; all of it persists keyed by a stable anchor so it survives re-inserting the card. Apart from that one user-confirmed delete, Storylight never writes to a source card: the card is read-only during import.
- L-5.11 **Library view** (built): library → collection → grouping → image. Groupings are runs of visually similar frames, drawn as stacks of prints with deterministic scatter, and may be named, gathered by dragging one onto another, or carved into a new stack from a selection of frames. A similarity control retunes a collection live.

---

## 6. Masking & Local Adjustments

Each mask carries the full basic-panel adjustment set applied locally.

- M-6.1 Mask types: brush (size/feather/flow, erase, auto-mask edge detect), linear gradient, radial gradient, luminance range (with smoothness), color range (eyedropper + tolerance), **AI: subject, sky, background, person-parts (face/skin/hair/clothes)** via SAM 2 + semantic models on ONNX Runtime.
- M-6.2 Mask algebra: any mask combines with add / subtract / intersect / invert — same model as LR's, but exposed as a visible expression tree, not buried menus.
- M-6.3 Red/color overlay visualization, per-mask opacity, mask density/feather post-controls.
- M-6.4 AI masks compute in ≤ 2 s on GPU at proxy resolution and refine at full res on demand; results cached in catalog.
- M-6.5 Masks are named and referenceable — the assistant (§10) can target "the subject mask" or create new ones.

---

## 7. Crop / Geometry

- G-7.1 Crop tool with aspect lock presets + custom, rule-of-thirds/golden overlays, angle readout.
- G-7.2 Straighten by drag-a-line; auto-straighten from horizon detection.
- G-7.3 Perspective: auto upright (vertical/full) via line detection + manual 4-corner and keystone sliders.
- G-7.4 All geometry non-destructive and re-editable, applied as a single GPU warp pass (combined with lens correction — one resample, not two).

---

## 8. HDR Merge — the flagship example of progressive disclosure

The default path is **one click**: select a bracket, hit Merge, get a float DNG with automatic alignment, weighting, and deghosting. Everything below is the Advanced drawer — every knob Lightroom hides, exposed when you want it. Two merge engines, one UI.

- H-0 One-click merge with sensible defaults; the resulting merge's auto-chosen settings are inspectable afterward (open the drawer and see exactly what it did), and any of them can be changed and re-merged.

### 8.1 Bracket handling
- H-1 Auto-detect brackets: group by EXIF timestamp proximity + exposure-delta pattern; manual grouping override.
- H-2 Merge dialog shows every frame with: thumbnail, EV, include/exclude toggle, per-frame weight multiplier, and "reference frame" selector (Lightroom picks this silently; here it's yours).

### 8.2 Engine 1 — Raw-domain merge (default, the HDRMerge idea done better)
Merge **before demosaic**, in Bayer space, producing a 32-bit float linear DNG that then flows through the normal develop pipeline. No baked tone mapping — "tone mapping" is just your normal sliders on a file with 20+ stops in it.

- H-3 Alignment: selectable — none / translation (median-threshold-bitmap) / affine (ECC) / full homography (feature match + RANSAC) — with a manual nudge mode (arrow keys shift a frame in ¼-px steps while viewing a difference blink).
- H-4 Weighting: noise-optimal per-pixel weights from a sensor noise model (shot + read noise, calibrated per ISO from the files themselves); user-editable weight-vs-level curve per frame for artistic override.
- H-5 Deghosting: algorithm choice (off / reference-based / consensus), strength slider, and — the big one — a **paintable ghost map**: view the detected ghost mask as an overlay, brush to force "use reference frame here" or "blend here". Lightroom's low/med/high becomes a mask you can edit.
- H-5b **Per-region source selection masks** — the ghost map generalized: paint any region and assign it an arbitrary subset of the source frames ("only photo A here", "A and B here"). Noise-optimal blending (H-4) still applies *within* the chosen subset; unpainted regions use the automatic merge. Source masks are per-merge, savable in merge presets, and verifiable via the frame-contribution view (H-6).
- H-6 Highlight strategy: per-channel clipping-aware fill from shorter exposures; visualization of which frame "won" each region (frame-contribution false-color view).
- H-7 Output: Bayer float DNG (compact) or demosaiced linear float DNG; full EXIF carried over; merged file auto-stacked with sources in the library.

### 8.3 Engine 2 — Exposure fusion (Mertens)
For the "natural look straight to SDR" path — no radiance map, no tone mapping step.
- H-8 Exposed controls: contrast / saturation / well-exposedness weight exponents, pyramid depth, per-frame weights. Same alignment + deghost stack as Engine 1.

### 8.4 HDR output (display and export)
- H-9 Display: merged results viewable in true HDR on HDR monitors via the native scRGB viewport (§2C) with a live clipping/nits heatmap.
- H-10 Export: SDR (tone-mapped by your develop settings), **HDR AVIF / JPEG XL (PQ/HLG)**, and **gain-map JPEG (Ultra HDR)** — one file that looks right on both SDR and HDR screens; this is what Google Photos and modern phones use.
- H-11 Batch: save any merge configuration as a preset; queue N brackets through it in background.

---

## 9. Configurability System

The unifying design decision: **every user-triggerable action is a Command** — `{ id, title, category, args-schema, handler }` — registered in one registry. Hotkeys, menus, the command palette, *and the MCP tools Claude calls* are all just different front-ends binding to command IDs. **Built** (JW 2026-09-05, "love it. Let's do it"): the registry, `command_list` / `command_run` and the MCP tools generated from it are in @docs/design/commands-and-ops.md; the palette is #528.

- C-9.1 The user's keymap lives in the catalog (`keymap_get` / `keymap.set`), over shipped defaults, and is edited in Settings > Keyboard (as built; not a `keymap.json5` file). **Default profile mirrors Lightroom Classic's shortcuts** (R = crop, K = brush, J = clipping, ± ratings, etc.) so muscle memory transfers; a second "clean" profile for fresh starts. *(The Lightroom-mirroring default is an AI proposal, not a JW requirement: #446.)*
- C-9.2 In-app hotkey editor: searchable command list, press-to-bind, conflict detection, per-module contexts (Library vs Develop bindings can differ, as in LR).
- C-9.3 `menus.json5` defines the entire menu tree as data referencing command IDs — add, remove, reorder, nest anything. Broken references degrade gracefully with a lint warning, never a crash.
- C-9.4 Command palette (Ctrl+K): fuzzy-search every command; shows current binding; hit Enter to run.
- C-9.5 Panels collapsible/reorderable/hideable per module; layouts saved as named workspaces.
- C-9.6 Theming via CSS custom properties; dark default; user themes are a CSS file drop-in.
- C-9.7 User configuration lives in the catalog (the keymap, settings in `meta`), as built, not in JSON5 files; themes are CSS custom properties. (The original goal, files in one directory that can be versioned in git and synced, was not built.)

---

## 10. Claude Control (over MCP)

- A-10.1 **No in-app chat panel** (JW, 2026-09-12, item 120: "no chat panel in storylight"). Claude drives Storylight from outside, over MCP (README, "MCP surface conventions"); the MCP client (Claude Code) is the conversation. Its writes are direct, undoable history steps, as built (`photo_flag_set`, `stack_*`, `develop_set`, ...), with no propose-then-confirm; JW did not ask for a confirm step.
- A-10.2 The assistant gets one tool per command, generated from the command registry (`command_list`, `command_run`), plus read tools (`frame_list`, `sheet_get`, `frame_metrics_get`, `histogram_get`, ...). The original sketch of editing-specific tools (`get_edit_state`, `create_mask(type, target)`, `adjust_mask`, `describe_image`) is a wish list, not built; masks are the `masks` setting of `develop_set`.
- A-10.3 "Make her less orange" → vision identifies subject → `create_mask(subject/person-skin)` → temperature/saturation deltas on that mask. The chat states what it did in one line.
- A-10.4 Each write the assistant makes is its own undoable history step; a call that names several photos (`develop_set` with filenames) is one step for all of them.
- A-10.5 Hard boundary: the tools manipulate edit parameters and library metadata; none deletes or overwrites an original. `frame_render` writes new JPEGs to a directory the caller names.
- A-10.6 Ambiguity: the model asks in its own conversation (the MCP client); it never guesses destructively.
- A-10.7 **Culling assistant**: the assistant operates on a selection or stack, not just the open image - "select two shots from this group focusing on her hair and eyes." As built it ranks with `stack_rank_get` and `frame_metrics_get` (sharpness, exposure, the face and eyes where detected), looks at contact sheets and crops (`sheet_get`, `crop_get`; with no x/y the loupe centres on the camera's AF point from a Canon CR3's maker notes, else the largest detected face, else the middle, and says which), and writes picks and rejects with `photo_flag_set`, each an undoable step (a propose-then-confirm step was the original idea and was not built). Same mechanism covers batch requests ("prep these 40 for export").

---

## 11. Export & Integrations

- E-11.1 Export presets: format (JPEG/TIFF/PNG/AVIF/JXL, incl. HDR + gain-map per H-10), resize rules, output sharpening, color space, metadata inclusion, filename template.
- E-11.2 Destinations behind one Rust trait (`ExportDestination`), shipped: **local folder**, **Google Photos**, **Immich**, **WebDAV/SMB path**, **custom command hook** (run any exe/script per exported file — the universal escape hatch).
- E-11.3 Google Photos: OAuth 2 with the `photoslibrary.appendonly` scope. Note: since Google's March 2025 API change, third-party apps can upload and manage *their own* uploads but can no longer read your whole library — uploading (our use case) is unaffected. Uploads land in the main library; optional auto-album per export.
- E-11.4 Background export queue with progress, retry, and per-destination rate limiting.
- E-11.5 **Contact sheet export**: render a group/selection as a labeled grid image (filename + capture time + exposure summary per tile; configurable columns, tile size, images per page), designed for AI-assisted review outside the app. Tile-size guidance is part of the feature: AI vision models downscale each uploaded image to ~1.15 MP, so a 9-up sheet yields ~520 px effective tiles (composition/expression judgments) while 4–6-up yields ~700+ px (edit-quality judgments); sending images as separate attachments beats any sheet for critical sharpness.
- E-11.6 **Headless CLI (`slcli`)**: library and export operations scriptable from PowerShell/cmd — first commands: `slcli sheets <dir>` (time-gap scene grouping → contact sheets + JSON manifest). The CLI shares the core crates with the app; anything the command registry can do should eventually be reachable headlessly.

---

## 12. Non-Functional Requirements

- N-1 Windows 10 21H2+ / Windows 11; DX12-capable GPU required for the full experience (DirectML for AI); 16 GB RAM recommended.
- N-2 Cold start ≤ 3 s to interactive grid on a 100k-image catalog.
- N-3 Latency targets per P-4.4; import of 1,000 raws indexes (embedded previews) in ≤ 60 s, standard previews build in background.
- N-4 Data safety: originals are read-only to the app except explicit user-invoked move/rename/delete (delete = Recycle Bin, always).
- N-5 Everything reachable by keyboard; UI scales per-monitor DPI correctly.
- N-6 No telemetry. No network traffic except user-configured export destinations and AI provider.
- N-7 Installer < 30 MB (excluding optional ONNX models, downloaded on first use ~200 MB).
- N-8 **Portability**: v1 targets Windows, but the app must stay portable for its open-source future. The stack is cross-platform by construction (Rust, wgpu abstracting DX12/Vulkan/Metal, Tauri, SQLite, ONNX Runtime); all genuinely platform-specific code — HDR swapchain setup (DXGI), folder watching (`ReadDirectoryChangesW`), the ONNX execution provider (DirectML) — lives behind Rust traits with a documented porting surface, so Linux/macOS ports are contributions, not rewrites. No vendor lock-in: nothing may require NVIDIA/CUDA; AI runs on DirectML (any DX12 GPU) with CPU fallback.

---

## 13. Build vs Reuse

| Capability | Reuse | Build |
|---|---|---|
| Raw decode | rawler / LibRaw | — |
| Demosaic | algorithms from RT/darktable | WGSL ports (GPU) |
| Lens correction DB | lensfun | GPU warp shader |
| ICC | lcms2 | display/HDR transform glue |
| Metadata/XMP | exiv2 | LR-compatible sidecar schema |
| Alignment (HDR) | OpenCV ECC (maybe) | MTB + manual nudge UI |
| Merge/weights/deghost | concepts from HDRMerge | **all code — this is the moat** |
| Exposure fusion | Mertens paper | WGSL implementation |
| Tone curve, dehaze, clarity | darktable references | own WGSL |
| AI masks | SAM 2, sky-seg models, ONNX Runtime | prompting/refinement UI |
| Catalog | SQLite | schema + watcher + query DSL |
| UI shell | Tauri 2, Svelte (built as plain JS instead — see §3 note) | command registry, viewport seam |
| Claude control | MCP server in the app, Claude Code as the client | tool bridge to the command registry |

**Also on the radar:** Ansel (the darktable fork) plus darktable and RawTherapee are the reference codebases for pipeline math. Read them freely; port algorithms deliberately (see licensing below).

---

## 14. Licensing

darktable / RawTherapee / Ansel / HDRMerge are **GPLv3**. Porting their code (even translated to WGSL) makes Storylight a derivative → Storylight should simply **be GPLv3**. For a personal/open tool this costs nothing and unlocks two decades of raw-processing math. LibRaw (LGPL/CDDL), lensfun (LGPL), lcms2 (MIT), OpenCV (Apache-2), SAM 2 (Apache-2), ONNX Runtime (MIT) all coexist fine under a GPLv3 app.

---

## 15. Roadmap

| Phase | Deliverable | Exit criterion |
|---|---|---|
| 0 ✅ | **Walking skeleton**: open a raw, GPU demosaic, exposure+contrast sliders, native GPU viewport (SDR, sRGB output assumed: no HDR, 10-bit or monitor profile yet) inside Tauri shell | **Done** — slider-drag render ~3 ms, viewport move + render ~4.5 ms vs a 50 ms target; seam proven |
| 1 ◐ | Develop v1: full basic panel, tone curves, crop/rotate, history, XMP sidecars<br>*(the parametric tone curve's four region sliders, crop/straighten/flip, undo and XMP sidecars built; point and RGB curves not built; see @docs/app.md)* | Edit a real shoot start-to-finish |
| 2 ◐ | Library: catalog, import, grid/filmstrip, ratings/flags, collections, folder export<br>*(import + library views built; SQLite catalog built (schema version: `CURRENT_VERSION` in `crates/catalog/src/schema.rs`), flags and colour labels persist; star ratings not yet)* | Replace LR for culling |
| 3 | **HDR merge Engine 1** + bracket detection + float DNG + HDR display/export | Better merges than LR on your own brackets |
| 4 | Masks: brush/gradients/ranges + local adjustments | — |
| 5 | AI masks (SAM 2) + mask algebra UI | — |
| 6 | Command registry UX polish: hotkey editor (built, Settings > Keyboard), palette (#528, built), menu editor (not built). The registry exists: @docs/design/commands-and-ops.md | — |
| 7 | Claude control over MCP: edit control + culling assistant (no in-app chat panel, JW 2026-09-12) | "Make her less orange" works; "pick the two sharpest of these five" works |
| 8 | Destinations: Google Photos, Immich, WebDAV, command hook; Engine 2 fusion; gain-map export | LR uninstalled |

Phase 0 is deliberately front-loaded with the two highest-risk items (pipeline latency, viewport seam). If either fails, fall back to Option B (Rust + Slint native UI) with the same core crates — the architecture isolates the shell precisely so this pivot is cheap.

## 16. Top Risks

1. **Viewport-in-webview seam** (input, DPI, overlays) — prototyped in Phase 0; fallback documented above.
2. **Raw-format long tail** — rawler + LibRaw fallback covers ~everything; unknown cameras degrade to embedded JPEG with a warning.
3. **Scope creep** — Lightroom is 20 years of code. The spec's cuts (no Map/Book/Print/Web, no sync, no video) are load-bearing; defend them.
4. **AI model performance on iGPUs** — DirectML covers most; proxy-resolution masking keeps it usable, full-res refine is on-demand.
