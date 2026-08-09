# Storylight

Dear future developer,

Here's what you need to know to work on this code.

Storylight is a raw photo editor and library manager for Windows, built for the
amateur photographer: the basics — import, cull, tone, merge, export — should be
faster and easier than Lightroom, with fine-grained control one drill-down away
rather than in your face. It is early. Some of it is real and load-bearing; some
of it is scaffolding with an honest sign on it. This letter tells you which is
which so you don't mistake one for the other.

## The big pieces

- **A Rust core in a crate workspace** does all the real work: `pipeline` (raw
  decode + the GPU image pipeline that is the Develop engine), `ingest` (getting
  photos off a card safely), `catalog` (the SQLite state store + XMP sidecars),
  `library` (grouping a shoot into piles, culling, quality scoring), and `cli`
  (`slcli`, the same core driven headlessly).
- **A Tauri 2 shell** wraps a plain HTML/JS UI (no framework, no bundler) around
  the core, and — the one clever bit — composites a **native GPU window** inside
  the webview for the photo itself. Web tech for the chrome and configurability;
  a native DirectX surface for colour fidelity and sub-millisecond slider
  latency. Why this and not a pure browser or pure native app is argued in
  @docs/SPEC.md §2; the short answer is that the browser owns your keyboard and
  colour pipeline, and pure-native makes the configurable UI slow to build.
- **Four views**: Home, Import, Library, Develop.

Read @ARCHITECTURE.md next — it's the one-screen map, and it `@`-links down into
a document per subsystem (@docs/architecture/pipeline.md, ingest.md, library.md,
shell.md, data.md). @docs/app.md is the running "what's actually built" ledger;
@docs/SPEC.md is the north star we're aiming at.

## What's done, and what works well

- The **native-viewport seam** — the highest-risk architectural bet — is proven:
  **0.5 ms core render, 2.4 ms round-trip** against a 50 ms budget.
- **Verified import**: copies off a card with per-file blake3 verification,
  preserves capture times, never writes to the card, and won't delete an
  original it hasn't confirmed. This discipline was hardened by an adversarial
  code review that found (and we fixed) real data-loss bugs.
- **Similarity grouping**: a two-pass clustering that turns a shoot into piles
  of like frames (draft piles; naming one keeps it), tuned against a real
  678-frame concert.
- **Sharpness/quality scoring**: 1–5 per frame, validated against hand-labelled
  examples, structured as a composite of "issues" so more than sharpness can be
  added later.
- The full **Basic develop panel** runs per-pixel in one WGSL shader, fed by a
  **GPU compute demosaic** (a few ms; the old CPU loop was ~950 ms). Edits
  persist per photo in the catalog and mirror to LR-compatible XMP sidecars.
- **Background work never gets in the way**: index passes run on an isolated
  thread pool, keep running when you navigate away, stream partial results
  (piles form on screen mid-scan), and are all visible in the header Tasks
  button. The design and the Lightroom research behind it: @docs/async.md.
- **Culling basics**: click a pile to open it full-screen (the loupe), arrow
  keys to move, P/X/U to pick/reject/clear — flags persist and reach XMP.

## What's known-unknown, or left undone

Be honest with yourself about these; they're where the dragons are.

- **The catalog is young.** State lives in a WAL-mode SQLite catalog
  (`catalog.slcat`) with LR-compatible XMP sidecars; Develop edits persist per
  photo. It landed recently — treat its edges (migration, corruption rebuild,
  sidecar interop) as needing real-world mileage. See @docs/architecture/data.md.
- **The demosaic is GPU but simple** — a WGSL compute pass collapses each Bayer
  quad to one pixel at half resolution in a few ms (was ~950 ms on the CPU).
  Quality-grade interpolation (AMaZE/RCD) and full-res-for-zoom are still ahead.
- **Develop is per-pixel only.** Texture/Clarity/Dehaze, sharpening, denoise all
  need neighbour-pixel passes that don't exist yet (they're shown greyed, not
  faked). No crop, masks, or HDR merge yet — all specced, none built.
- **Grouping uses a hand-rolled image descriptor**, not the CLIP embedding the
  spec envisions; its cross-time merge only reaches ~8 minutes.
- **UI state is in memory**: reopening returns to Home.
- Quality thresholds are absolute and fitted to one collection — they'll want
  recalibration, and sensor noise inflates the sharpness metric on high-ISO
  frames.

The authoritative, up-to-date gap list lives at the end of @docs/app.md.

## How to compile and run

You need the Rust toolchain (stable, MSVC), Node is **not** required at runtime
(only for occasional `node -c` syntax checks during development), and WebView2
(ships with Windows 11).

```bash
cargo build -p storylight
target/debug/storylight.exe
```

There is no separate front-end build — the UI is embedded at compile time, so a
UI-only change still needs `cargo build`, and a rebuild fails while the app is
running (kill it first). The headless CLI:

```bash
cargo build -p storylight-cli
target/debug/slcli.exe sheets "path/to/a/shoot"   # see docs/slcli.md
```

There are eval harnesses under `crates/library/examples/` (grouping and
sharpness calibration) that reproduce the tuning decisions — run them if you
change those metrics.

## The architecture, as currently built for

Windows first (Windows 10 21H2+/11), DX12 GPU, but **portable by construction**
and headed for open source: Rust, wgpu (abstracts DX12/Vulkan/Metal), Tauri,
SQLite, ONNX Runtime — the platform-specific bits (DXGI swapchain, folder
watching, DirectML) sit behind seams so Linux/macOS ports are contributions, not
rewrites. No NVIDIA/CUDA lock-in. Licensed GPLv3 (it ports algorithm ideas from
darktable/RawTherapee lineage; @docs/SPEC.md §14).

If something here contradicts what you see in the code, trust the code and fix
the doc — and if you find a doc that turns out to be wishful rather than true,
that's worth saying out loud in the commit.

Good luck. It's a fun one.

— Claude Opus, and Johnathon Wright &lt;jw@mustmodify.com&gt;
