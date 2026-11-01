# The brush mask (#148): a plan, before any code

Status 2026-11-01: **a plan for review** (Dev-1, board 2451). Nothing is built. Read with @docs/design/masking.md (the
masks that exist, §6 recommendations 3 and 5) and @docs/design/editing-requirements.md (M2, MUST: "Brush (size, feather,
flow, edge-aware auto-mask)"; SPEC M-6.1: "brush (size/feather/flow, erase, auto-mask edge detect)"; SPEC's default key
for it is K). The facts below were read from main `9aa76ecf` (a survey by file and line, listed at the end).

## 1. What is there, and what is not

Built: masks with components joined by Add/Subtract/Intersect, kinds Luminance, Hue, Linear, Radial and **Raster** (a stored
alpha, 1024 long side, uploaded once into one of 8 `R8Unorm` 1024 x 1024 texture layers, sampled bilinearly in the picture's
own space), the red overlay and the gradient handles drawn in the wgpu layer, pointer input forwarded out of
`viewport_wndproc` as `viewport://pointer` events, one undo step per drag. **Not there:** any brush, any way to modify a raster
after it is made (`mask_raster_put` is `INSERT OR IGNORE`: a row is written once), pen pressure, a cursor drawn in the wgpu
layer, a render-time edge refinement.

## 2. The decision: strokes are DATA in the edit, rasterized into an existing raster layer

Two ways to keep what the user painted:

| | A. Stroke list in the edit (recommended) | B. A painted raster saved to the catalog |
|---|---|---|
| What is stored | per stroke: the points (picture space, 0..1), size, feather, flow, erase | the alpha bytes (0.7 to 1 MB per photo per mask) |
| Edit / history size | a stroke simplified to about 20-80 points is 0.3-1.5 KB of JSON; history keeps two copies of the `masks` array per step: kilobytes | the id is tiny, but every committed stroke is a new immutable row (nothing deletes superseded rows today: they would pile up) |
| Undo | free: the `masks` array changes and the existing `develop.set` history restores the old one | needs a new raster row per step and a way to garbage-collect them |
| Resolution | re-rasterized from the points at whatever the layer is (1024 now; a higher resolution later changes nothing stored) | fixed at what was painted |
| Shader | **unchanged**: a brush component reaches the shader as `Kind::Raster{layer}` | unchanged |
| Cost | CPU stamping on each change (section 5) | a 1 MB write per stroke |
| Reverses if | a stroke list grows past a few hundred KB per mask (cap strokes, or bake into a raster at that point) | |

**Recommendation: A.** It is the shape masking.md rec 3 already names ("brush is a stamped-path raster") and rec 5 gives it its
place ("editing is by adding brush, range or gradient components on top"). It also keeps the edit small, undoable and
re-rasterizable, which matters because masks are "an edit".

How it fits: a new component kind `Brush { strokes }` in the edit (`ComponentEdit`) and in `masks::Kind` on the CPU side only.
When an edit is applied (`apply_edit`, which already calls `raster_layers` and `sync_mask_rasters` on every render), a Brush
component is **rasterized on the CPU from its strokes into a 1024 x 1024 alpha**, keyed by a hash of its strokes
(`brush-<hash>`), and uploaded to the next free raster layer exactly as an AI raster is (`set_mask_raster`, once per hash;
the layer tag check already skips an unchanged one). The shader, the CPU mirror's `Kind::Raster`, the export path and the
histogram all keep working without a change. A brush and an AI mask share the 8 layers: the cap is 8 rasters in all.

Stamping (the raster step, `masks.rs`, pure and CPU-testable): a stroke is a polyline in picture space; walk it at a spacing of
a fraction of the size (a quarter), at each step add a round stamp of radius `size` (in units of the picture's height, as the
radial mask does, so equal radii are a circle) with a falloff over the outer `feather` of the radius; **flow** is how much one
stamp adds to what is under it (`a = a + flow * stamp * (1 - a)`, Lightroom's build-up; 100% paints solid at once); **erase** is
`a = a * (1 - flow * stamp)`. Strokes apply in order, so an erase stroke removes what an earlier stroke painted.

## 3. Input

The path exists and the brush joins it: `WM_LBUTTONDOWN/MOUSEMOVE/LBUTTONUP` -> `viewport://pointer` -> the listener in
`ui/masks.js` (`onMaskPointer`), which already converts client pixels to picture space (`maskClientToUv`, handling the
letterbox, crop, flips and quarter-turns).

- **Moves arrive at full mouse rate**, unthrottled. The brush buffers points in the UI and sends them per animation tick: the
  existing `pushDevelop` already keeps one render request in flight and the render thread applies only the last `Params` of a
  batch. A stroke is simplified (drop points closer than a fraction of the brush size, then Ramer-Douglas-Peucker) before it
  goes into the edit.
- **Restrictions today**: `maskHandlesActive()` is false while zoomed in or straightened (the gradient handles' limitation). A
  brush is most wanted when zoomed in. The conversion functions assume neither; **the first slice allows the brush only at
  fit and straighten 0** (said on screen), and zoom/straighten support is the second slice.
- **A brush cursor** (a circle at the brush's size) is not drawn anywhere today. It is drawn in the display shader like the
  gradient handles (a ring at the pointer's picture position, sent as a uniform from the `hover` events the window already
  emits every 50 ms; **moves while the left button is held also move it**). The native cursor is set to "cross" while the
  tool is armed (that name already exists).
- **No pressure**: the pointer events carry none. A pen is a separate, later question (section 8, Q6).

## 4. Undo and persistence

- One stroke is one undo step: capture `before = {...developState}` on "down", accumulate and live-render without committing,
  call `commitUndoSnapshot(before)` once on "up" or "cancel" (the pattern of a gradient handle drag, masks.js 603-611).
- The edit stores the stroke list inside the mask's component, in the `develop_edits.params` JSON (no schema step, no new
  rows). A mask's strokes are capped (for example 200 strokes or 100 KB; past it the user is asked to start another brush
  mask). `#152` (own catalog rows) stays JW's call and does not block this.
- XMP: not carried (the writer does not carry masks today), as for every mask.

## 5. Cost (to be measured in the first slice; the estimate)

- **Stamping**: a 1024-square layer; a stamp of radius r px touches pi r^2 pixels. A stroke across the picture at size 5% of the
  height (r about 34 px, spacing 8 px) is about 100 stamps of 3,600 pixels: **0.4 M pixel-writes, a few ms on one core**. A heavy
  edit of 50 such strokes re-rasterizes in tens of ms; the full list is re-stamped on each change (the hash changes). During a live
  stroke only the new stroke is stamped on top of the previous result (cache the last raster by the previous hash), so the live
  cost is one stroke's stamps per frame.
- **Upload**: 1 MB `write_texture` per change (the AI raster path pays the same once). The resample step `set_mask_raster` does
  (a w x h raster bilinear-resampled to the square) is skipped for a brush: it is rasterized square already.
- **GPU memory**: unchanged (the 8 layers exist whether used or not: 8 MiB).
- **45 MP files**: the picture size does not matter, the raster is 1024 square over the picture; the brush edge is therefore
  soft at full-resolution export (a 1024 raster magnified bilinearly, as AI rasters are). Acceptable for a soft-edged brush;
  a hard-edged fine brush at 45 MP wants a larger layer (`RASTER_SIZE` is a constant; 2048 is 32 MiB for 8 layers): Q5.

## 6. Tests

Following the masks' own pattern (survey):
1. **CPU stamping**, unit tests in `masks.rs`: one stamp's alpha at the centre, at the feather edge and outside; flow build-up
   over repeated stamps (flow 100% solid, 25% builds up); erase removes; stroke order matters; the same strokes give the same
   raster (determinism, so the hash is a valid key); simplification keeps the endpoints and stays within a tolerance.
2. **GPU parity**, like `a_stored_raster_is_a_mask_and_the_gpu_matches_the_cpu_mirror`: a brush mask renders the same as the CPU
   mirror within the existing tolerance (it is the Raster path, so this is mostly a wiring test).
3. **App**: a brush component in an edit reaches the pipeline as a raster layer (like `raster_components_find_their_layers_by_id`),
   is rasterized once per hash (like `applying_an_edit_loads_its_rasters_once`), and a stroke list past the cap is refused.
4. **ui-smoke**, the pattern of "gradient handles on the photo": synthetic `viewport://pointer` down/move/up events draw a stroke;
   assert one undo snapshot, the mask's strokes in the edit, the cap and the zoom/straighten refusal message.
5. **A live check in the app**: paint a stroke on a real photo, see the red overlay, move a slider on the mask, undo, redo.

## 7. Slices

1. **First slice (proves it end to end)**: one brush mask, round brush, size and feather, flow fixed at 100%, no erase: arm the
   tool (key K or a button in the Masks tab), paint at fit, see the overlay, the mask's local sliders apply, one undo per stroke,
   saved and reloaded with the edit, measured stamping and upload times. CPU stamping + the component kind + the UI tool.
2. Flow, erase (a second mode of the same tool), the brush cursor, zoom and straighten support.
3. Edge-aware auto-mask: the range machinery of #149 (luminance and hue weights) applied to each stamp's alpha; needs the
   pixel under each stamp, so it belongs on the GPU or on a read-back of the 1024 preview: a design of its own.
4. Refine Edges / a render-time guided filter against the full-resolution photo (shared with AI masks, which today are refined
   once at creation).

## 8. Questions for JW (one per line; the Tech Lead asks them one at a time)

- Q1. Do you want the brush now? Your order put it last of the manual masks (after the gradient and the radial, which are built).
- Q2. Lightroom's brush has size, feather, **flow** and **density** (flow: how fast it builds up as you keep painting; density: the most it can reach). Do you want both, or is size, feather and one strength enough?
- Q3. Erase: Lightroom has an Erase mode (a second brush, `Alt` held). Is holding a key to erase right, or a button in the panel?
- Q4. Is K the right key to arm the brush (SPEC's default), and `[` / `]` to change its size?
- Q5. At full size (45 MP export) a brush edge is as sharp as a 1024 pixel mask magnified: soft. Do you paint hard-edged areas that must follow a fine edge exactly, or is a soft brush with feather what you use? (A larger mask costs memory; the auto-mask edge detect is the other answer.)
- Q6. Do you use a pen tablet (pressure)? The window does not receive pressure today; it is a separate piece of work.
- Q7. Must you be able to paint while zoomed in? (The first slice works at the fit view only; zoom is the second slice.)
- Q8. A photo may have up to 8 masks and the AI masks share 8 raster slots with brushes: is 8 enough?

## 9. What I read (main 9aa76ecf)

`app/src-tauri/src/main.rs`: `viewport_wndproc` 382-446, `emit_pointer` 344, `ComponentEdit`/`KindEdit` 1147-1178, `raster_layers` 1283,
`sync_mask_rasters` 1297-1311; `ui/develop.js`: the pointer dispatcher 1394, `commitUndoSnapshot` 2452, `pushDevelop` 2542;
`ui/masks.js`: `maskHandlesActive` 513, `maskClientToUv` 557, drag/undo 580-617, `replaceMasks` 177;
`crates/pipeline/src/masks.rs`: caps 16-24, `Kind` 39-62, `sample_raster` 71, tests 318-497; `crates/pipeline/src/lib.rs`:
`set_mask_raster` 3918, the parity tests 6893-7237; shaders `pipeline_common.wgsl`: `raster_alpha` 583, `mask_alpha` 696,
`gradient_handles` 760; `crates/catalog`: `mask_rasters` (schema v18), `mask_raster_put` (INSERT OR IGNORE);
`app/src-tauri/src/mutations/develop.rs`: `set` 532 (one history row per changed top-level key, `masks` included).
