# Export: the developed photo, full size, as a file

**Status:** v0.1 (2026-09-13), planner, for the Code Reviewer and then a
builder. Phase 1 is ready to build; it does not depend on JW's export
settings (item 143, open), which choose defaults and options in Phase 2.
Todo #84. JW (2026-09-13, item 142): "remember that ultimately, the exports ARE
critical since that's the final deliverable."

## 1. In plain English

Today Storylight cannot save an edited photo. The only "export" is a Claude
tool that writes the camera's own preview JPEG and ignores the edits. This
plan adds the real thing: take a photo with its Develop edits, render it at
full size through the same code that draws it on screen at 100%, and write a
JPEG with its camera metadata. What you see in Develop at 100% is what the file
contains.

## 2. What exists (read before building; a code map, 2026-09-13)

- **Decode:** `Viewport::decode_raw` / `finish_raw` (crates/pipeline/src/lib.rs
  ~:2015, :2051). The Bayer plane is uploaded whole as `R16Uint` (~:2279) and
  stays on the GPU (`ImagePlane.sensor`).
- **Two demosaics on the GPU.** `demosaic_half_cs` (demosaic.wgsl ~:205) makes
  the half-size working image (4096x2732 for a 45 MP R5) that Develop shows
  when zoomed out; `demosaic_full_cs` (Malvar-He-Cutler, ~:247) makes a
  full-resolution window when a pane magnifies past 1:1 (`demosaic_window`
  ~:1963, `ensure_detail` ~:1906), capped at `DETAIL_MAX_PX` = 24 MP per window
  (~:1235), taking any rect. There is no full-resolution CPU demosaic.
- **Where edits apply.** In the demosaic pass: as-shot white balance,
  highlight reconstruction, the DCP chain, out to linear sRGB primaries. Then
  denoise (a compute pass). In the fragment shader: `graded_color`
  (pipeline_common.wgsl ~:401: temperature/tint, exposure, the tone sliders,
  the parametric curve, texture/clarity, dehaze, Encrisp, vibrance/saturation),
  then in `fs_main` (display.wgsl ~:267) vignette, `display_encode` (sRGB, with
  the raw base tone), then sharpening in encoded space. **Crop, straighten,
  flips and orientation are UV maths in the shader** (display.wgsl ~:286-324),
  mirrored in Rust by `FrameGeometry` / `effective_crop`.
- **Readback.** Production has only the histogram's buffer readback
  (~:2876). Off-screen render to a texture plus `copy_texture_to_buffer`
  exists in tests (`render_rgb_shown` ~:3456, with the 256-byte row alignment
  ~:5343). The production target is the window's surface.
- **Encoders.** `image`'s `JpegEncoder` is used for thumbnails and sheets. No
  TIFF output, no ICC embedding, no EXIF or XMP written into an output file.
  MCP `frame_render` (app/src-tauri/src/mcp.rs ~:1227) writes the embedded
  preview with helpers worth reusing: `export_dir`, `refuse_library_dir`,
  `write_new_jpeg` (~:1130-1181).
- **Colour.** Working space linear sRGB primaries, `Rgba16Float`; output is
  sRGB-encoded; no display ICC. So an sRGB JPEG matches the shader output
  directly.
- **Tasks.** `run_job_task` (tasks.rs ~:735), progress (~:143), outcome on
  drop. A generic task cancel is being added with the HDR merge (#588 4b,
  working id `task.cancel`, its name is JW item 157); export uses the same one.

## 3. Design (Phase 1)

### 3.1 One rule: export = Develop at 100%, tile by tile

The file is rendered by the same shaders, with the same parameters, as the 1:1
Develop view. No second implementation of any edit. Concretely:

1. Decode the raw as Develop does (or take it from the wanted list's store,
   #533, when it is there).
2. Cover the cropped, rotated output frame with tiles, each at most
   `DETAIL_MAX_PX`, with an overlap margin wide enough for every
   neighbourhood operation (the demosaic's 5x5, denoise, sharpening's radius,
   clarity and dehaze sample mips, see 3.2). For each tile: `demosaic_window`
   for the source rect the tile needs (through the inverse of the crop and
   rotation), then the display pipeline into an off-screen `Rgba16Float`
   target at exactly 1:1, then read it back (256-byte aligned rows) and copy
   the tile's interior into the output buffer.
3. Encode (3.3) and write (3.4).

### 3.2 Matching the 1:1 view exactly

Texture, clarity and dehaze read mips of the half-size working image at LODs
relative to it, shifted by the on-screen `view_lod` (display.wgsl ~:340);
sharpening's radius is in photosites. The export must use exactly the values
the 1:1 view uses for the same pixel, not "corrected" ones. The test that
holds this: render a 1024x1024 region in the 1:1 view (the tests' readback
helper) and the same region from the export path, and compare: at most one
8-bit level apart per channel. If the tiles show seams, the margin is too
small; the test includes a region across a tile edge.

### 3.3 The file

- JPEG, 8-bit sRGB, quality 90 by default (Phase 2 makes it JW's setting),
  4:4:4 chroma (no subsampling: it softens colour edges).
- Embed an sRGB ICC profile (a small, freely licensed sRGB profile, its source
  and licence recorded beside it), so colour-managed viewers show it right.
- Metadata: camera, lens, exposure, ISO, capture time, copied from the raw;
  Orientation written as 1, because rotation is baked into the pixels;
  rating and flag as XMP. Choose the EXIF writer by a small comparison
  (a crate, or a minimal APP1 writer), measured and licence-checked; GPS kept
  as the raw has it until JW says otherwise.
- Never overwrite: an existing name gets a numbered suffix, as import does.

### 3.4 Where and how it runs

- A task: `Class::Action`, normal priority, `Resource::GpuDecode`, progress
  per tile, cancellable through the generic task cancel. The command returns
  the task id at once; nothing waits on the window thread (CONTRIBUTING §6b).
  The result is announced with the existing task facts.
- Phase 1 UI: "Export…" on the open photo in Develop and on a selection in
  the Library, writing to a folder the user picks (remembered), never into a
  collection's folder (`refuse_library_dir`). Name: the original's stem plus
  `.jpg`. Several photos export one after another as one task.
- MCP: `frame_render` moves onto this path (the developed render), its
  description says so, and the old preview-only behaviour is removed.

### 3.5 Not in Phase 1

Resizing, output sharpening, other formats (TIFF, 16-bit, AVIF/JPEG XL),
other colour spaces, presets, watermarks, HDR output, and the float DNG
(merged HDR) as a source (Develop cannot open it yet, WP6). Phase 2 adds what
JW's answers to 143 and its follow-ups ask for.

## 4. Measure first

1. Time and memory to export one 45 MP R5 raw on JW's machine, per stage
   (decode, per-tile demosaic + render, readback, encode, write), cold and
   from the wanted list's store. Expect the encode to dominate; paste it.
2. The tile size and margin that give no seam (the 3.2 test) at the lowest
   time.
3. Whether a debug build is fast enough to be usable (JW runs a debug build);
   if the encode is the slow part in debug, compile the encoder crate at
   opt-level 3 in the dev profile (as other heavy crates may already be).

## 5. Tests (fail first)

- **Parity:** the 1:1-view vs export region test (3.2), including across a
  tile edge, on a raw with every slider moved, a crop and a straighten.
- **Geometry:** export of a cropped, straightened, flipped portrait has the
  crop's size in pixels and is upright with Orientation 1.
- **File:** the JPEG decodes, is sRGB with the embedded profile, carries
  camera, lens, exposure and capture time, and does not overwrite.
- **Task:** progress per tile; cancel mid-way leaves no partial file; the
  outcome is "cancelled".
- **MCP:** `frame_render` returns the developed render (differs from the
  embedded preview when an edit is set).

## 6. For JW (item 143 open; follow-ups numbered by the Code Reviewer)

His usual Lightroom export settings decide Phase 2: format and quality, size,
output sharpening, colour space, metadata to keep or strip, file naming,
destination, presets. Phase 1's defaults (full size, sRGB JPEG q90, metadata
kept, original name, a folder you pick) stand until then.
