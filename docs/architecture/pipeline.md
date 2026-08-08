# Architecture: the image pipeline & Develop

Up: @ARCHITECTURE.md · Source: @crates/pipeline/src/lib.rs, shader
@crates/pipeline/src/shaders/display.wgsl · Intent: @docs/SPEC.md §4

The `pipeline` crate is the Develop engine and the proof of the whole
architecture. It decodes a raw, gets its pixels onto the GPU, and renders them —
edited — onto a **native window**, not into the webview.

## The seam (the important part)

`Viewport::new(hwnd, w, h)` (@crates/pipeline/src/lib.rs) takes a raw Win32
window handle and builds a wgpu **DX12** surface on it. That handle belongs to a
Win32 child window the shell creates inside the Tauri window
(@app/src-tauri/src/main.rs, `create_viewport_child`). The web UI positions a
`<div id="viewport">` and tells Rust where it is via `set_viewport_rect`; Rust
`MoveWindow`s the child to match.

Two traps, both learned the hard way and worth not re-learning:

1. **Z-order.** WebView2 hosts its own child HWND covering the client area. Ours
   must be raised with `SetWindowPos(HWND_TOP)` on every move, or the page paints
   over the GPU surface. Symptom: a viewport that stays background-coloured while
   every command returns success.
2. **Clear before decode.** The decode is ~1 s; if you don't `clear()` and
   present a blank frame first, the *previous* photo sits on screen during the
   load. `open_image` clears, presents, then decodes.

Measured end-to-end: **0.5 ms core render, 2.4 ms round-trip** against a 50 ms
budget. The seam is not the bottleneck; the CPU demosaic is.

## The op chain

The render path is scene-referred linear in, display-encoded out, and mirrors
how a photographer thinks. The whole Basic panel runs **per pixel** in one WGSL
fragment shader (@crates/pipeline/src/shaders/display.wgsl):

```
sample → orientation → white balance → exposure → highlights/shadows/whites/blacks
       → contrast → parametric tone curve → vibrance/saturation → vignette → grain
       → display encode
```

Parameters travel as six `vec4`s in a 96-byte uniform; the Rust side
(`PipelineParams`) packs them and the UI (@ui/develop.js) sends only the fields
it changed. Everything here is per-pixel on purpose. **Texture, Clarity, Dehaze,
sharpening and denoise are deliberately absent** — they need neighbouring pixels,
so they belong in their own blur/convolution passes, not a line in this shader.
The UI shows them greyed rather than faking them.

## Orientation

Applied in the shader by swizzling UVs, so rotation is free (no pixel copy).
The gotcha: **`RawImage.orientation` is `Normal` for CR3** — the real EXIF
orientation lives in the decoder's metadata. `load_image` reads it via
`exif_orientation()` (decoder → `raw_metadata` → `exif.orientation`), the same
source the import grid uses. The shader handles the full EXIF 1..8 set; the
display-aspect swap covers every quarter-turn (5/6/7/8).

## The demosaic is a placeholder

`demosaic_half` is a scalar, single-threaded, half-resolution CPU loop: each
Bayer 2×2 quad → one linear RGB pixel, black-level subtracted, white-balanced.
It is correct enough to see the photo and ~950 ms/frame slow. **Replacing it
with a WGSL demosaic (AMaZE/RCD from RawTherapee/darktable, ported) is the first
Phase-1 pipeline task** and the biggest single perf win available. It is
`pub` because `slcli` reuses it for contact-sheet tiles.

## What Develop cannot do yet

- Persist edits (no catalog — see @docs/architecture/data.md).
- Any neighbour-pixel op (see above).
- Crop/geometry, masks, HDR merge — all specced (@docs/SPEC.md §6–8), none built.
- 1:1 / zoom; it renders at fit-view proxy resolution only.
