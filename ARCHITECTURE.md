# Storylight — Architecture (top level)

This is the map. It explains the shape of the whole system in one screen, then
hands off to a deeper document per subsystem. Every `@`-reference below points
at a file you can open; follow them down as far as you need.

- The detailed spec — the feature destination we're building toward: @docs/SPEC.md
  (this is *what* we intend to build; the one north star — *why* — is the
  manifesto at the top of @README.md)
- What is actually built today, and every known gap: @docs/app.md
- The headless CLI companion: @docs/slcli.md
- Async / background work / memory model (and the Lightroom research behind it): @docs/async.md
- Observed-but-deferred issues, with real data, for when there's appetite to revisit: @docs/concerns.md
- JW's major decisions, in his words with dates: @docs/DECISIONS.md. What still waits on him, and what was decided while he was away: the question store (`question_list`, CONTRIBUTING section 2)
- The look of the UI (layout, colour, wording, icons): @STYLE.md
- What's not done yet: the todo list in the dev store (`todo_list`, CONTRIBUTING section 2)
- Landed plans, kept only for their reasoning — **not needed on init, skip them**: @docs/old/README.md
- Start here if you are new: @README.md, then @AGENTS.md (the rules every session follows, the roles)
- How to change the code safely alongside other sessions (the build script, worktrees, landing, the dev tools): @CONTRIBUTING.md
- The four principles (the priority order, at the top of @README.md); the engineering standards and how we code: @CODING.md
- The MCP server Claude Code talks to — hosted in the running app, reached via the thin `storylight-mcp` relay (@crates/mcp-proxy): @app/src-tauri/src/mcp.rs; tool definitions in @crates/mcp-proxy/tools.json; authoring guide @docs/building-mcp-tools.md; the skills that teach a Claude to *use* it: @skills/

## The priority order

When two pieces of work compete, this is the order they yield in — **user
experience**, then **being a good neighbour to the machine**, then **the
user's actions**, then **the chores**. Stated and reasoned in
@docs/async.md; worth reading before adding anything that runs in the
background. The subtlety: what *triggered* a piece of work does not set its
rank — opening a collection starts the grouping scan, and the scan is still a
chore, while merging two stacks is an action. A chore never makes the app
unusable, and an action is never implemented by waiting on one. Being a good
neighbour does not hold an action back either: **a heavy action gives up its
speed, not its turn** (the health gate never holds an action; a heavy one is
paced).

## The one big idea

Storylight is a **hybrid desktop app**: a Rust core doing all the image and
catalog work, in one process with a WebView2 UI, **plus a native GPU viewport**
for the one rectangle that shows the photo. The web UI is where configurability
and iteration speed live; the native DirectX surface is where latency lives and where colour fidelity
is meant to live (the goal: today it is a plain SDR sRGB surface, with no monitor profile and no 10-bit or HDR output). The seam between them — a native child window composited
inside the webview — is the hardest and most important piece of the shell, and
it is proven working (a slider-drag render ~3 ms vs a 50 ms budget). The reasoning
behind choosing this over a pure browser app or a pure native app is in
@docs/SPEC.md §2.

```
        ┌─────────────────────────── Tauri window ───────────────────────────┐
        │  WebView2 (HTML/JS UI)                                              │
        │   Home · Import · Library · Develop  →  invoke() commands           │
        │                                                                     │
        │   ┌───────────────── native Win32 child HWND ─────────────────┐     │
        │   │  wgpu / DX12 swapchain  ← the image, GPU-rendered         │     │
        │   └───────────────────────────────────────────────────────────┘     │
        └─────────────────────────────────────────────────────────────────────┘
                         │ (in-process, no serialization on the hot path)
        ┌────────────────┴───────────── Rust core (crate workspace) ──────────┐
        │  pipeline · ingest · catalog · library · vision · metrics · bus     │
        │  grade · threads · flight · cli                                     │
        │  mcp-proxy (storylight-mcp relay, a separate exe)                   │
        └─────────────────────────────────────────────────────────────────────┘
```

## The crate workspace (@Cargo.toml)

Each crate is a subsystem with its own architecture note:

| Crate | Does | Deep dive |
|---|---|---|
| `pipeline` | raw decode → GPU image pipeline → native viewport; the Develop engine | @docs/architecture/pipeline.md |
| `ingest` | card detection, event grouping, verified import; and the workspace's **base crate**: most of its modules are not about import. It holds what other crates share: thumbnails and their cache, the app-wide `Settings`, path keys (`pathkey`), local data folders (`localdata`), the content key, the rendered-picture and denoise caches, `rawwhite`, passwords | @docs/architecture/ingest.md |
| `catalog` | the SQLite catalog (all persistent state) + XMP sidecars | @docs/architecture/data.md |
| `library` | collections, similarity grouping, manual stacks, quality scoring | @docs/architecture/library.md |
| `metrics` | system-health sensing (CPU/mem/disk/GPU → a 0–4 score); also the work-scheduling place table (`place.rs`); depends on `grade` and `threads`, consumed by the shell | @docs/design/task-system.md §7 |
| `bus` | the message bus — broadcasts (facts, alive messages only) and requests (one receiver, a reply) that any subsystem and the JS UI ride; user actions are request receivers in `app/src-tauri/src/commands/` (topics listed in @docs/design/messaging.md); depends on `flight` (it records spans) and `threads` | @docs/async.md "The message bus" |
| `grade` | the report-card letter read off a 0–4 score: the one rule the photo rubrics (`library`) and the health metrics (`metrics`) share; depends on nothing | `crates/grade/src/lib.rs` |
| `cli` | `slcli` — a standalone contact-sheet tool (scene split by capture-time gaps, Lightroom catalog read); it uses `ingest` and `pipeline` and does not open the Storylight catalog | @docs/slcli.md |
| `mcp-proxy` | `storylight-mcp` — dependency-free relay that pumps MCP JSON-RPC between Claude Code and the running app's named pipe; opens no catalog. Owns `tools.json` (the one copy of the tool definitions) and a one-shot `list` / `call` command line | @README.md "MCP surface conventions" |
| `vision` | person and face detection through ONNX Runtime (YuNet, RT-DETRv2, YOLO11n; DirectML or CPU chosen at session creation). A dependency of `library` (its `subjects` module runs RT-DETRv2 + YuNet on the CPU inside the analysis decode); ONNX Runtime is downloaded at build time and linked statically; the models are downloaded, not in git (@crates/vision/MODELS.md). Also the masking trial's ADE20K semantic segmentation, BiRefNet foreground masks and guided-filter / colour-key edge refinement (`segment`, `refine`, `tile`, `ade20k`), which the app's AI masks use through `library::ai_mask` (the Sky and Subject masks, Auto Texture). The shell also calls `vision` directly | @docs/design/person-detection-trial.md, @docs/design/masking-trial.md |
| `threads` | the one way Storylight starts a thread of its own: `spawn_named(name, kind, prio, f)`, and thread priority | `crates/threads/src/lib.rs` |
| `flight` | the flight recorder's ring: spans of the last two minutes, in memory only (observability) | `crates/flight/src/lib.rs` |
| `devtools` | dev tools only, not in the app: the dev store and the storylight-dev MCP tools the building sessions share (todos, claims, the board, build leases, schema-number claims) | `crates/devtools/src/lib.rs` |
| `costharness` | dev tools only, not in the app: a headless tool that measures how much each kind of background work slows the machine; never launches the app or opens AppData | @docs/cost-harness.md |
| the shell | Tauri app: views, the viewport seam, the `#[tauri::command]` surface | @docs/architecture/shell.md |

Three cross-cutting rules live in `crates/ingest` and `crates/catalog` and are
worth knowing before touching either:

- **Paths have one canonical spelling** — lowercased, forward-slashed — defined
  in @crates/ingest/src/pathkey.rs. Never lowercase or join a path inline;
  `canon`, `dir_prefix` and `join` exist because doing it by hand produced two
  separate data-loss bugs. Windows accepts forward slashes, so nothing converts
  on the way to the filesystem; only display does.
- **Every table has `created_at` and `updated_at`**, in unix seconds, stamped
  by the database (column defaults and triggers — SQLite has no `ON UPDATE`),
  not by callers. **Any** write touches `updated_at`, with no exceptions.
  `photos` and `develop_edits` additionally carry **`edited_at`** (`REAL` unix
  seconds with a fraction), moved only by a *content* change: it is the version
  token the XMP sidecar drain compares, and a bookkeeping write must not
  disturb it. Both are documented in @docs/architecture/data.md and on
  `v6_edited_at` in @crates/catalog/src/schema.rs. A new table gets the first
  two; a user-edit column added to `photos` or `develop_edits` needs a new
  migration that recreates `photos_edited` or `develop_edits_edited` with the
  column in its `AFTER UPDATE OF` list, or edits to it will not stamp.
  `EDITED_BY` is only the frozen v6 list, not the live one; where to find the
  current lists, and the steps, are in @docs/architecture/data.md.
- **Schema changes go through the numbered ladder** in
  @crates/catalog/src/schema.rs. The version is read at open, each step runs in
  its own transaction and is stamped only on success, and a catalog from a
  newer build is refused rather than downgraded. Never edit a migration that
  has shipped (run by any real catalog; CONTRIBUTING 4 defines it) — add the next one.

Colour lives in two modules of the pipeline crate, and the order they run in
matters: @crates/pipeline/src/color.rs turns the camera's own numbers into real
colour (a measured matrix, chosen for the light the photo was shot under), and
@crates/pipeline/src/dcp.rs reads Adobe's profiles including their *taste* —
the tone curve and hue/saturation tables. The taste is not optional garnish:
Adobe's matrix is deliberately conservative and the tables carry the
saturation, so a DCP rendered without them is flatter than no profile at all.
Both run inside the demosaic, so everything downstream sees corrected colour.

Source anchors: pipeline @crates/pipeline/src/lib.rs · ingest
@crates/ingest/src/lib.rs · library @crates/library/src/lib.rs · shell
@app/src-tauri/src/main.rs.

## The data model

Two nouns dominate and are worth internalising before reading code:

- **The hierarchy is catalog → collection → stack → image.** A *collection* is
  one imported shoot (a folder on disk). A *stack* is a run of visually similar
  frames inside it, drawn as a stack of prints. **The catalog is a tree of
  positioned elements** (schema v14 `entries`, JW 2026-08-29): every stack sits
  under its collection, and every photo under its stack or loose under the
  collection, each with a `position` among its parent's children — the order
  the user dragged the grid into (#131/#140). Stacks carry a `draft` flag: a
  **draft stack** (`draft=1`) is the clustering algorithm's suggestion —
  disposable, a re-cluster may replace it — and a **kept stack** (`draft=0`) is
  one the user has curated (named, merged, split, carved), which re-clustering
  never touches. Any user edit promotes a draft to kept. **Membership is
  exclusive** — a photo has one entry — so a merge is just "this stack = the
  union" and the sources give up those frames. A photo is *in a stack*, *loose*
  (placed in the collection: a single, or dissolved/dragged out by the user), or
  has *no entry* (not grouped yet). Opening a collection **reads** its stacks (no
  re-cluster); clustering is **incremental** (it groups only photos with no
  entry), and grouping is complete when every photo has one. An *image* is one
  file. "Library" is the UI
  name for the catalog. (In code and in catalog scopes the older word `grouping`
  survives for compatibility — read `Grouping`/`grouping` as "stack".)
- **Events vs scenes are different things at different scales.** An *event*
  (import screen) is a whole shoot, split by hour-scale time gaps — the unit you
  name and import once. A *scene/stack* (library) is a subdivision within it,
  split by minute-scale gaps plus visual similarity. Never share one threshold
  between them. Full reasoning: @docs/SPEC.md §L-5.9a.

Where state lives is its own note: @docs/architecture/data.md. The short
version: persistent state is a **WAL-mode SQLite catalog** at
`%APPDATA%\Storylight\catalog.slcat` (@crates/catalog), mirrored to
LR-compatible **XMP sidecars** next to each raw (flags + develop edits), plus
on-disk caches for thumbnails and sharpness. Develop edits persist per photo.

## How a photo flows through the system

1. **Import** (@docs/architecture/ingest.md): a card is detected, its media
   grouped into events by capture-time gaps, copied to the library (hashed as
   it comes off the card, each copy's size and header checked, then by default
   verified by a background re-read), and recorded in the catalog. Originals are
   never modified; a card is never written to.
2. **Library** (@docs/architecture/library.md): a collection's frames are
   clustered into draft stacks by a two-pass similarity algorithm — streamed
   live to the screen while the scan runs (@docs/async.md). Clicking a stack
   opens a **drawer** (a bottom sheet, not a full-screen swap — the collection
   grid stays visible and interactive above it, since dragging a photo out of
   the drawer onto another stack is a core move) where you flag picks/rejects
   (P/X/U), rubber-band-select (drag over empty space; shift adds; ctrl
   toggles one), name (which keeps a draft), merge, split, and carve stacks; a
   "Check sharpness" pass scores each frame 0–4 (0 worst, 4 best). Key bindings are a lookup
   table (`KEYMAP` in `ui/library-base.js`), overridable and persisted to the
   catalog, not hard-coded.
3. **Develop** (@docs/architecture/pipeline.md): opening a frame decodes the
   raw, demosaics it in a WGSL compute pass, builds a mip-chain blur pyramid
   from it, and runs the Basic-panel op chain — now including
   Texture/Clarity/Dehaze/Encrisp, which read that pyramid as a real
   neighbour-pixel blur — in a WGSL fragment shader on every slider move. A
   256-bucket RGB+luma histogram runs as a compute shader sharing the exact
   same grading math (both shaders are built by concatenating
   `pipeline_common.wgsl` onto a stage-specific entry point at shader-module
   build time — wgpu/WGSL has no `#include`, so this is how the display shader
   and the histogram stay in lockstep instead of hand-duplicated and drifting).
   Edits persist per photo in the catalog (saved on slider release) and mirror to
   XMP sidecars. Each photo has one persisted undo history in the catalog's
   `history` table (scope `image:<path>`, only the settings each gesture changed;
   Ctrl+Z and the MCP `history_*` tools step it; @docs/design/messaging.md).

## What is proven, and what is scaffolding

- **Proven:** the viewport seam and its latency; verified import with real
  data-safety discipline; two-pass similarity grouping (calibrated on one real
  shoot, not yet validated on a held-out collection); the sharpness metric (calibrated against hand-labelled frames of one shoot;
  on two JW-flagged shoots, Witchy and Into The Orchard, the scores did not predict his picks on people and sharpness alone did on the
  garden shoot, #780: it is a usability filter, not a ranking of taste); the
  background-work model (isolated index pool, live partial grouping, task
  registry + Tasks button — @docs/async.md); and the `catch_unwind` boundary
  around every third-party raw/thumbnail decode, since `rawler` can *panic*, not
  return `Err`, on an unusual real file (an in-camera HDR-merged DNG did).
  The catalog's migration retry and corruption rebuild are NOT in this list:
  they work in tests and on this machine, and have no real-world mileage yet
  (below, and @docs/app.md "Known gaps").
- **Scaffolding / placeholder:** the demosaic is a WGSL compute pass, simple-quad
  at half resolution for the whole image and, at full resolution for a
  zoomed-in view, RCD (on by default; Settings has one switch each for Develop,
  preview-view and export) or Malvar-He-Cutler; the catalog is new and lightly travelled (its migration retry and corruption rebuild work in tests and on the dev machine, not yet in the field); Texture/Clarity/Dehaze
  work now (a real GPU blur pyramid, not faked) but are approximations of
  their reference algorithms (local-contrast ratio instead of a true Local
  Laplacian filter; Encrisp's dark-channel-prior dehaze uses a coarse/sharp
  mip blend instead of a proper guided filter) — the todo list has the
  upgrade path; noise reduction (a compute pass over the zoomed-in window)
  and capture sharpening (an unsharp mask in the display shader) are simple
  filters matched to Lightroom's defaults on one frame; grouping uses a
  hand-rolled descriptor, not the CLIP embedding the spec envisions; its pass 2
  joins a run only to a group whose whole centroid is near, so a slowly
  drifting session cannot chain into one stack (@docs/architecture/library.md).

The authoritative, continuously-updated list of gaps is the end of
@docs/app.md.
