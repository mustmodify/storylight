# Architecture: the image pipeline & Develop

Up: @ARCHITECTURE.md · Source: @crates/pipeline/src/lib.rs, shaders
@crates/pipeline/src/shaders/display.wgsl and demosaic.wgsl · Intent:
@docs/SPEC.md §4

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
   load. `open_image` clears, presents, then decodes — unless `open_preview`
   (#128) already painted the camera's embedded preview (~250 ms), which then
   stays up as the loading visual. A prefetched frame (`prefetch_decode`, the
   decode-ahead cache for a frame's neighbours) skips the decode entirely, and
   non-raws (JPEG/TIFF/PNG) take `load_rgb_image` into the same working texture
   (@app/src-tauri/src/main.rs `open_preview`/`open_image`).

Measured end-to-end: **0.5 ms core render, 2.4 ms round-trip** against a 50 ms
budget. The seam is not the bottleneck; the raw decode is.

## The op chain

The render path is scene-referred linear in, display-encoded out, and mirrors
how a photographer thinks. The whole Basic panel runs **per pixel** in one WGSL
fragment shader (@crates/pipeline/src/shaders/display.wgsl):

```
geometry (crop / straighten / flip) → orientation → sample → white balance
       → exposure → highlights/shadows/whites/blacks → contrast
       → parametric tone curve → vibrance/saturation → vignette → grain
       → display encode (→ crop guides, while the crop tool is open)
```

Geometry is a UV mapping ahead of the sample, not a pixel pass: the output frame
maps through the crop rect, the straighten rotation and the flips, then the EXIF
swizzle. It is display-shader-only (the histogram re-derives the crop mask
itself, `inside_crop` in histogram.wgsl).

Parameters travel as **nine `vec4`s in a 144-byte uniform** (`Params` in
@crates/pipeline/src/shaders/pipeline_common.wgsl — the seven Basic/effects
vec4s plus `crop` (the effective rect) and `geom` (straighten cos/sin, aspect,
flip/guide flags)); the Rust side (`PipelineParams`) packs them and the
UI (@ui/develop.js) sends only the fields it changed. Anything needing a
per-mask parameter set will need a storage buffer rather than more uniform
(@docs/design/masking.md §5).

Most of that shader is per-pixel on purpose. **Texture, Clarity, Dehaze and
Encrisp are the exceptions and they are real now**: `load_image` box-downsamples
the working image into a **mip chain** after demosaic (@crates/pipeline/src/shaders/mipgen.wgsl),
and the display shader reads it with `textureSampleLevel` at a nonzero LOD as a
genuine local-contrast reference — not a per-pixel fake. Encrisp is a second,
spatially adaptive dehaze (dark-channel-prior-style) that estimates transmission
per pixel from that same pyramid. **Sharpening and denoise are still absent** —
they need their own neighbour pass, and the Detail panel is shown greyed rather
than faked.

## Orientation

Applied in the shader by swizzling UVs, so rotation is free (no pixel copy).
The gotcha: **`RawImage.orientation` is `Normal` for CR3** — the real EXIF
orientation lives in the decoder's metadata. `load_image` reads it via
`exif_orientation()` (decoder → `raw_metadata` → `exif.orientation`), the same
source the import grid uses. The shader handles the full EXIF 1..8 set; the
display-aspect swap covers every quarter-turn (5/6/7/8).

## The demosaic (GPU, half-resolution)

`load_image` demosaics on the GPU: the full Bayer plane is uploaded as an
R16Uint texture and a WGSL compute pass (@crates/pipeline/src/shaders/demosaic.wgsl,
built once as `DemosaicPass`) collapses each 2×2 quad into one linear **sRGB**
pixel — black-level subtracted, white-balanced, put through the camera's colour
profile, written straight into the Rgba16Float working texture. ~950 ms of serial CPU work became a few ms of GPU time, and
the ~225 MB of transient CPU buffers per photo open are gone; `open_image` is
now dominated by the raw decode. The device requests
`max_texture_dimension_2d = 16384` (the default 8192 is narrower than a 45 MP
Bayer plane; `using_resolution` keeps software adapters working). Linear-DNG
RGB raws (`cpp > 1`) are rejected honestly rather than demosaiced to garbage.

## Colour (in the demosaic)

Until 2026-08-15 there was **no colour conversion at all** — camera RGB went to
the screen as though it were already sRGB, which was the single biggest reason a
photo looked different here than in another raw developer.

@crates/pipeline/src/color.rs now builds a camera→sRGB matrix from rawler's
measured database, interpolating between the tungsten and daylight
characterisations for the light the photo was actually shot under (DNG-style, in
mireds). @crates/pipeline/src/dcp.rs reads Adobe `.dcp` profiles, including the
*taste* — tone curve, hue/saturation map, look table — which is not optional:
Adobe's forward matrix is deliberately conservative and the tables carry the
saturation, so a DCP rendered matrix-only is flatter than no profile at all.

It runs **in the demosaic**, not the display shader, so the blur pyramid and the
histogram both see corrected colour. That is also why changing profile re-decodes
the file: the Bayer texture is dropped after load.

The tables reach the GPU as a read-only storage buffer, indexed by hand rather
than sampled — hardware filter weights carry few fractional bits and vary by
vendor, so a sampler would only approximate the CPU path and the parity test
would have to be loosened past usefulness. Both paths share
`ColorProfile::apply`, and `gpu_matches_cpu_through_an_adobe_profile` compares
every pixel of a real raw (worst channel difference 0.0019 on an R5, 0.0005 on a
5D Mark III — f16 storage rounding, not disagreement).

Read @docs/design/color-profiles.md before touching any of this: it records
three traps that shipped-looking-plausible in the first attempt, including that
`RawImage::xyz_to_cam` is vestigial in rawler 0.6.0 and returns all-NaN.

The quad-collapse is still simple (not AMaZE/RCD-grade interpolation) and
half-resolution only — fine at fit-view, revisit for 1:1 zoom; a
`demosaic_full_cs` entry point can share the module and bind layout. Parity
with the CPU reference is enforced by tests (`cargo test -p
storylight-pipeline`; set `STORYLIGHT_TEST_RAW` to also run the real-file
parity test, which agrees within one f16 ulp).

The CPU `demosaic_half` remains `pub` because `slcli` reuses it for
contact-sheet tiles; its math and the shader's must stay in lockstep.

## What Develop cannot do yet

(Edits *do* persist now — per photo in the catalog, saved on slider release,
restored before first paint, mirrored to XMP; see @docs/architecture/data.md.)

- Sharpening and denoise — the remaining neighbour-pixel ops (see above).
- Crop, rotate, straighten and flip **are built** (2026-08-23, @TODO.md
  #143/#144; `set_crop_tool`, `PipelineParams::straighten`/`effective_crop`),
  and the overlay fork #142 is settled: overlays draw in the wgpu layer, pointer
  input is forwarded from `viewport_wndproc`. Still missing: perspective (#145),
  masks and HDR merge (@docs/SPEC.md §6–8, @TODO.md #145–#152, design in
  @docs/design/masking.md). No geometry-parameter hash exists yet;
  @docs/design/masking.md recommendation 6 wants one before AI-mask embeddings
  are cached.
- 1:1 / zoom **and pan** — it renders at fit-view proxy resolution only, so
  panning is engine work (@TODO.md #146), not a UI knob.
