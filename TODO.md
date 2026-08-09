# TODO

What's not done, roughly ordered by size. @docs/concerns.md is the sibling
list: observed issues deliberately deferred, with data. This one is forward-
looking work, not yet started or only partly started.

## Small / bounded

- **Auto tone button.** Discussed 2026-08-09, not yet built: a histogram-based
  auto-tone (percentile black/white point stretch, mid-gray exposure target)
  above the white-balance sliders in Develop. Realistic without ML — the
  256-bucket luma histogram it would run on already exists
  (`crates/pipeline/src/shaders/histogram.wgsl`).
- **Masking.** JW asked about it, then redirected before any discussion
  happened — fully open, no design yet. Worth scoping against SPEC.md for
  what's already envisioned before proposing an approach.
- **Keymap rebinding UI.** The mechanism is real and persisted (`keymap_get`/
  `keymap_set`, `ui/library.js`'s `KEYMAP` + `setKeyBinding`), but there's no
  settings panel to drive it — today it's console-only.
- **Color labels have no UI.** Schema support exists (`labels` table,
  `xmp:Label` read/write); nothing in the app lets you set one.
- **RAW+JPEG sidecar collision.** `IMG_0001.CR3` and `IMG_0001.JPG` both hash
  to one `IMG_0001.xmp` (`with_extension("xmp")`); last writer wins. Needs a
  deliberate naming policy, not a quick fix — see CODE-REVIEW-FINDINGS.md
  finding #4 for the options considered and why none was picked yet.
- **Cross-restart undo history.** Ctrl+Z in Develop persists per photo for
  the session (leave and come back, it's still there) but resets on an app
  restart — the catalog's `develop_edits` table stores only the latest edit
  per photo, not a history. Real persistence needs a schema change, not a
  frontend tweak.

- **Converge the two contact-sheet renderers.** `slcli sheets` renders from
  full raw decodes (~1 s/frame, rich per-frame analysis: bracketing, shake
  risk); `crates/library/src/sheet.rs` renders from the thumbnail cache
  (milliseconds, pile-based, used by the `get_sheet` MCP tool). They duplicate
  layout and font handling. The thumbnail path should become the default and
  the analysis badges should move onto it, rather than keeping two.

- **MCP surface is read-only.** `current_screen_type`, `list_collections`,
  `list_catalog_sheets`, `get_sheet` all observe; nothing acts. Flagging or
  naming a stack from an assistant needs a write path, and a write path needs
  a decision about confirmation — an assistant rejecting 40 frames on its own
  reading of a contact sheet is not obviously something to allow unprompted.

- **`list_collections` returns everything, unfiltered.** 120 collections
  today, including ~30 `Temporary Folder <GUID>` scratch directories and
  `_contact-sheets` output folders that were registered as collections. Both
  the noise and the lack of paging will get worse; the scan that registers
  collections should probably skip its own output directories.

## Medium — real features, bounded scope

- **Local Laplacian filter for Clarity/Texture**, replacing the current
  local-contrast-ratio approximation (`texture_clarity` in
  `pipeline_common.wgsl`). Same mip pyramid infrastructure, edge-aware where
  the ratio trick can overshoot at hard edges. The single highest-value
  Develop-quality upgrade identified so far; see the chat log around
  2026-08-08 for the research (LLF-LUT++, darktable's local-laplacian-pyramids
  writeup) if picking this up.
- **A proper guided filter for Encrisp's dehaze**, replacing the coarse/sharp
  mip blend `edge_aware_dark` uses today. Would need real box-filter passes
  (mean_I, mean_p, corr_Ip at a fixed radius) rather than two extra mip taps —
  more GPU work than the current approximation, genuinely more correct.
- **RCD demosaic**, replacing the 2×2 quad-collapse half-res demosaic.
  Reference C++ exists in LibRaw's demosaic pack; recommended over AMaZE for
  speed with comparable detail retention. Closes a gap the docs already flag.
- **Scene-aware Auto** (different behavior for a portrait-of-a-person vs. a
  landscape scene) — genuinely a computer-vision problem, not a histogram
  heuristic. Don't conflate with "portrait orientation" (trivial, already
  known from EXIF) — clarify which is meant before scoping. Depends on local
  AI infra below.
- **Grouping's transitive pass-2 merge chain.** A slowly-drifting scene (a
  sunset) can chain-merge a whole 9-minute session into one pile via
  union-find over adjacent-similar runs — not a bug, the intended "turn away
  and come back" mechanism working as designed, just surprising at scale. See
  @docs/concerns.md's 2026-08-09 entry for the real data and the options
  (tighter thresholds, chain-length capping, or the CLIP-embedding rewrite
  below) — deliberately deferred, not forgotten.

## Bigger bets — real projects, not quick adds

- **Local AI** (raw denoise, general denoise, super-resolution) via `ort` +
  DirectML — the same stack SPEC.md already commits to for scene-clustering
  embeddings (§L-5.9b), so this would share infrastructure rather than add a
  new dependency family. darktable 5.6's AI subsystem (RawNIND UtNet2,
  NIND UNet, RealPLKSR) is a good reference point for scope and models.
  Genuinely bigger than anything else on this list — model packaging, a new
  runtime dependency, tiling logic for large images.
- **CLIP-embedding grouping**, replacing the hand-rolled dhash + 4×4 color-grid
  descriptor per SPEC.md §L-5.9b. Would also be the principled fix for the
  transitive-merge issue above, not just a threshold tweak.
- **Full-res demosaic for 1:1 zoom** — today's pipeline is half-res only.
- **Detail panel** (sharpening, denoise) — needs its own neighbour-pass
  infrastructure, doesn't exist at all yet.
- **Crop, perspective/upright, HSL panel, tone-curve graph** (only the region
  sliders exist today) — all specced (SPEC.md "Develop controls (v1)" /
  "v1.5"), none built.

## Product decisions, not engineering

- RAW+JPEG sidecar naming policy (see above).
- How aggressively Auto tone should push (a Lightroom-style "gentle" default,
  or something bolder) — worth a real conversation once the histogram-based
  version exists to try.
- Whether grouping's pass-2 chain-merge behavior should change at all — JW's
  read (2026-08-09) was "I like the idea in principle, but at some point it's
  no longer the same image" — a threshold/tolerance question, not obviously
  a bug to fix.
