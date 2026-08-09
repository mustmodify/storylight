# Storylight — Architecture (top level)

This is the map. It explains the shape of the whole system in one screen, then
hands off to a deeper document per subsystem. Every `@`-reference below points
at a file you can open; follow them down as far as you need.

- What we intend to build (the north star): @docs/SPEC.md
- What is actually built today, and every known gap: @docs/app.md
- The headless CLI companion: @docs/slcli.md
- Async / background work / memory model (and the Lightroom research behind it): @docs/async.md
- Start here if you are new: @README.md

## The one big idea

Storylight is a **hybrid desktop app**: a Rust core doing all the image and
catalog work, in one process with a WebView2 UI, **plus a native GPU viewport**
for the one rectangle that shows the photo. The web UI is where configurability
and iteration speed live; the native DirectX surface is where colour fidelity
and latency live. The seam between them — a native child window composited
inside the webview — is the hardest and most important piece of the shell, and
it is proven working (0.5 ms core render vs a 50 ms budget). The reasoning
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
        │  pipeline · ingest · library · cli                                  │
        └─────────────────────────────────────────────────────────────────────┘
```

## The crate workspace (@Cargo.toml)

Each crate is a subsystem with its own architecture note:

| Crate | Does | Deep dive |
|---|---|---|
| `pipeline` | raw decode → GPU image pipeline → native viewport; the Develop engine | @docs/architecture/pipeline.md |
| `ingest` | card detection, event grouping, verified import | @docs/architecture/ingest.md |
| `catalog` | the SQLite catalog (all persistent state) + XMP sidecars | @docs/architecture/data.md |
| `library` | collections, similarity grouping, manual piles, quality scoring | @docs/architecture/library.md |
| `cli` | `slcli` — the same core, driven headlessly (contact sheets, culling) | @docs/slcli.md |
| the shell | Tauri app: views, the viewport seam, the `#[tauri::command]` surface | @docs/architecture/shell.md |

Source anchors: pipeline @crates/pipeline/src/lib.rs · ingest
@crates/ingest/src/lib.rs · library @crates/library/src/lib.rs · shell
@app/src-tauri/src/main.rs.

## The data model

Two nouns dominate and are worth internalising before reading code:

- **The hierarchy is catalog → collection → pile → image.** A *collection* is
  one imported shoot (a folder on disk). A *pile* is a run of visually similar
  frames inside it, drawn as a pile of prints. Piles come in two states: a
  **draft pile** is the clustering algorithm's suggestion (ephemeral, recomputed
  every scan), and a **pile** proper is one the user has kept — by naming it or
  carving it out by hand — stored authoritatively in the catalog by filename, so
  it survives re-clustering. Naming a draft promotes it. An *image* is one file.
  "Library" is the UI name for the catalog; the two are used interchangeably in
  conversation but the UI commits to "Library". (In code and in catalog scopes
  the older word `grouping` survives for compatibility — read
  `Grouping`/`grouping` as "pile".)
- **Events vs scenes are different things at different scales.** An *event*
  (import screen) is a whole shoot, split by hour-scale time gaps — the unit you
  name and import once. A *scene/pile* (library) is a subdivision within it,
  split by minute-scale gaps plus visual similarity. Never share one threshold
  between them. Full reasoning: @docs/SPEC.md §L-5.9a.

Where state lives is its own note: @docs/architecture/data.md. The short
version: persistent state is a **WAL-mode SQLite catalog** at
`%APPDATA%\Storylight\catalog.slcat` (@crates/catalog), mirrored to
LR-compatible **XMP sidecars** next to each raw (flags + develop edits), plus
on-disk caches for thumbnails and sharpness. Develop edits persist per photo.
The old JSON ledger migrates automatically on first run.

## How a photo flows through the system

1. **Import** (@docs/architecture/ingest.md): a card is detected, its media
   grouped into events by capture-time gaps, copied to the library with
   per-file hash verification, and recorded in the catalog. Originals are never
   modified; a card is never written to.
2. **Library** (@docs/architecture/library.md): a collection's frames are
   clustered into draft piles by a two-pass similarity algorithm — streamed
   live to the screen while the scan runs (@docs/async.md). You cull by opening
   a pile into the loupe and flagging picks/rejects (P/X/U), naming (which
   keeps a draft), merging, splitting, and carving piles; a "Check sharpness"
   pass scores each frame 1–5.
3. **Develop** (@docs/architecture/pipeline.md): opening a frame decodes the
   raw, demosaics it in a WGSL compute pass, and runs the Basic-panel op chain
   in a WGSL fragment shader on every slider move. Edits persist per photo in
   the catalog (saved on slider release) and mirror to XMP sidecars.

## What is proven, and what is scaffolding

- **Proven:** the viewport seam and its latency; verified import with real
  data-safety discipline; two-pass similarity grouping (tuned against a real
  shoot); the sharpness metric (validated against hand-labelled frames); the
  background-work model (isolated index pool, live partial grouping, task
  registry + Tasks button — @docs/async.md).
- **Scaffolding / placeholder:** the demosaic is a WGSL compute pass but still
  simple-quad and half-resolution (quality interpolation and 1:1 zoom are
  ahead); the catalog is new and lightly travelled;
  Develop has only per-pixel ops (no Texture/Clarity/Dehaze/Detail, which need
  neighbour passes); grouping uses a hand-rolled descriptor, not the CLIP
  embedding the spec envisions.

The authoritative, continuously-updated list of gaps is the end of
@docs/app.md.
