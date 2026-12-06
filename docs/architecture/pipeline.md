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
`<div id="viewport">` and tells Rust where it is via `set_viewport_rect`; the
**render thread** (@app/src-tauri/src/render.rs) owns the `Viewport` and moves the
child to match with `SetWindowPos(HWND_TOP, SWP_NOACTIVATE | SWP_SHOWWINDOW |
SWP_ASYNCWINDOWPOS)`, *posted*, not sent. **Never `MoveWindow` the child from
another thread**: that call hung every time it was tried across threads
(@CONTRIBUTING.md section 6b; the seam section of @docs/architecture/shell.md has
the rest).

Two traps, both learned the hard way and worth not re-learning:

1. **Z-order.** WebView2 hosts its own child HWND covering the client area. Ours
   must be raised with `SetWindowPos(HWND_TOP)` on every move, or the page paints
   over the GPU surface. Symptom: a viewport that stays background-coloured while
   every command returns success.
2. **Clear before decode.** The decode is ~1 s; if you don't `clear()` and
   present a blank frame first, the *previous* photo sits on screen during the
   load. `open_image` clears, presents, then decodes — unless `open_preview`
   (#128; the full view and the preview view call it before `open_image`) already painted the camera's embedded preview (~250 ms), which then
   stays up as the loading visual. A frame the wanted list has already decoded
   (@app/src-tauri/src/decodes.rs: the open photo's neighbours, raw or not)
   skips the decode entirely. Non-raws (JPEG/TIFF/PNG) decode to pixels (`decode_rgb_image`, off
   the render thread like a raw's decode) and `load_decoded_image` puts them into
   the same working texture, converted to linear light on the GPU
   (@app/src-tauri/src/main.rs `open_preview`/`open_image`).

Measured (2026-08-23, CONTRIBUTING section 6b): a slider-drag render ~3 ms, a
viewport move + resize + render ~4.5 ms, against a 50 ms budget. The seam is not
the bottleneck; the raw decode is.

## The op chain

The render path is scene-referred linear in, display-encoded out, and mirrors
how a photographer thinks. The whole Basic panel runs **per pixel** in one WGSL
fragment shader (@crates/pipeline/src/shaders/display.wgsl):

```
geometry (crop / straighten / flip) → orientation → sample → white balance
       → exposure → highlights/shadows/whites/blacks → contrast
       → parametric tone curve → vibrance/saturation → vignette
       → display encode (→ crop guides, while the crop tool is open)
```

**The order is a rule (JW, #688).** A raw is read through the lens correction first, then the rest:

```
decode → demosaic → LENS (distortion and lateral CA resample where the pixel is read;
vignetting gain on the linear raw sample) → white balance (as shot unless edited)
→ camera matrix or profile → Light sliders → tone curve → colour sliders → effects
→ the user's Effects vignette (after the crop, separate from the lens's) → output
```

So an unedited raw shows the lens-corrected picture at the as-shot white balance with every slider at its default,
and Auto (#71) and the look match (#685) measure pixels that have had the lens correction and then the white
balance, never the undeveloped preview (`export::with_photo` gives them that). Whether the lens correction is on is
the photo's own choice (`lens_correction` in its edit), or the setting "Apply lens corrections to new photos" for a
photo with none (`lens::wanted`). `a_flat_field_stays_flat_under_a_strong_tone_curve` fails if the vignetting gain
ever moves after the tone curve.

Contrast bends each channel about scene middle grey (0.18) as a power curve,
`0.18 · (c / 0.18)^k` (`contrast_exponent` in pipeline_common.wgsl): `k = 1 +
contrast` from 0 up, and `k = 1 / (1 − contrast)` below 0. The negative side is
the mirror of the positive one (`k(−x) = 1 / k(x)`) and meets it with the same
slope at 0. The bottom of the slider is `k = 0.5`, not 0, so -100 halves the
distance in stops between any two tones instead of sending every pixel to
middle grey. How strong the negative side should be is a taste setting, not a
measured match to Lightroom. `slider_strips` (an ignored test, see
@crates/pipeline/live-tests/README.md) writes before/after pictures of one slider
from a real raw for judging that.

**Slider-feel rulings (JW, 2026-08-30; #364, #366, #489; relayed by the Code Reviewer, who numbered
his questions 21 to 24).** (21) Contrast below 0 is the mirror of the positive side (above). (22) Positive
Dehaze uses variant B, `dehaze_relative_veil`; variant A, `dehaze_contrast_led`, stays in the file for
comparison. (23) The +-100 sliders keep the gamma curve, less steeply (`CURVE_GAMMA` in `ui/develop.js`,
centred rows only). JW's words were "like 40% in the first three quarters"; the Code Reviewer's reading,
not JW's, is that the stretch that gives +-25 today (the middle half of the travel) should give about
+-40, so gamma about 1.32 (JW can correct it). (24) Texture is made much stronger. Each is one constant
or one call, named above.

Geometry is a UV mapping ahead of the sample, not a pixel pass: the output frame
maps through the crop rect, the straighten rotation and the flips, then the EXIF
swizzle. It is display-shader-only (the histogram re-derives the crop mask
itself, `inside_crop` in histogram.wgsl).

Parameters travel as **fifteen `vec4`s in a 240-byte uniform** (`Params` in
@crates/pipeline/src/shaders/pipeline_common.wgsl — the seven Basic/effects
vec4s, `crop` (the effective rect), `geom` (straighten cos/sin, aspect,
flip/guide flags), five per-pane rows for zoom: `view`, `outline`,
`label`, `band` and `detail`, then `sharpen`); the Rust side (`PipelineParams`) packs them and the
UI (@ui/develop.js) sends only the fields it changed. Anything needing a
per-mask parameter set will need a storage buffer rather than more uniform
(@docs/design/masking.md §5).

Most of that shader is per-pixel on purpose. **Texture, Clarity, Dehaze and
Encrisp are the exceptions and they are real now**: `load_image` box-downsamples
the working image into a **mip chain** after demosaic (@crates/pipeline/src/shaders/mipgen.wgsl),
and the display shader reads it with `textureSampleLevel` at a nonzero LOD as a
genuine local-contrast reference — not a per-pixel fake. Encrisp is a second,
spatially adaptive dehaze (dark-channel-prior-style) that estimates transmission
per pixel from that same pyramid.

**Highlights and Shadows weigh a pixel by its local brightness** (#650,
@crates/pipeline/src/shaders/guided.wgsl). After the mip chain is built, a few
small compute passes make the **base plane**: the log2 luminance of the first
mip level of at most 1024 px on its long side, smoothed by a self-guided filter
(LightCraft's: box radius 1.5% of the long side, epsilon 0.35 EV squared), so
it follows an edge and does not blur across it. The shader reads it at the
pixel's place and scales the pixel's own luminance by how much brighter its
surroundings are (`G_RATIO`, from `graded_color`); `tone` and `top_tone` weigh
Highlights and Shadows by that. The gain still multiplies the pixel, so the
texture inside a bright region keeps its contrast, a bright speckle in shade
(an edge, so its base stays bright) comes down, and no halo forms at a hard
edge. It is built once per load (about 60 ms on a 45 MP working image), not
when Exposure moves; it is bound as binding 5 of the display and histogram
groups, with a one-texel stand-in (-1000) meaning "none" (the embedded preview,
a failed build), where the pixel is weighed by itself as before.

The blur level follows the screen's mip level, up to the top of the chain. The
pixel itself is drawn from the level the picture's minification picks, so a
blur at a fixed level would be the pixel itself once the picture is shown that
small, and Texture would do nothing (smaller still, the ratio would invert).
Instead `local_contrast_ratio` (Texture, Clarity, and the Clarity share of
Dehaze and Encrisp) reads the blur at its base level (`LOD_TEXTURE` 2,
`LOD_CLARITY` 5) plus `view_lod`, how many levels coarser than the working
image the display draws the picture: `fs_main` takes it from the screen-space
derivatives of the texel position, 0 at 1:1 or zoomed in, 2 when the picture is
shown four times smaller. The chain has 9 levels (`MIP_LEVELS`, levels 0 to 8;
fewer when the working image's short side is under 256 px) and
`textureSampleLevel` clamps the read at the top one, so the blur is the same
number of levels coarser than the pixel only up to level 8. Clarity (and its
share of Dehaze and Encrisp) follows the screen while the picture is shown up
to 8x smaller than the working image, Texture up to 64x smaller. Beyond that
the blur stays at level 8, fewer levels coarser than the pixel, and those
sliders are weaker than at 1:1: a 4096 px working image in a 1400 px pane
(`view_lod` about 1.55) is well within both limits. Texture multiplies the pixel
by `pow(r, amount * TEXTURE_GAIN)` (r is the pixel over its blur, clamped 0.2 to
5; the gain is 2.0): always positive, so a thin dark edge gets darker without
being cut to black, which a linear mix at this gain would do. Clarity's linear
mix has a multiplier of at most 0.5 and cannot go negative; raising it above 1
needs the same form. Within the limit the
sliders keep their strength, and the radius is fixed in the photo at 1:1 and
above and stays the same size on screen below it. Encrisp's atmosphere and
dark-channel reads keep their fixed levels: they estimate haze in image terms.
The histogram has no screen and leaves `view_lod` at 0, so it stays at the
working-image level.

Clarity multiplies the pixel by `pow(r, amount * CLARITY_GAIN * weight)` (Texture
the same with `TEXTURE_GAIN` and no weight): always positive, so a negative
amount softens a bright spot over a dark blur and never cuts it to black. The
weight is a triangle on the square root of the pixel's luma at that point in
the chain (after exposure, tone, contrast and the curve, before a raw's default
look). It peaks at linear 0.25, which a JPEG shows at about 54% and a raw's
default look at about 79%, and is about 0.28 at linear 0.02, 0.85 at 0.18, 0.59
at 0.5 and 0.21 at 0.8.

Dehaze itself is one rule for every pixel, not an estimate of the haze.
Positive amounts use `dehaze_relative_veil` (JW chose this variant, 2026-08-30):
the haze in a pixel is taken as a share of its own darkest channel, so a
neutral is darkened in proportion, a colour loses its white component, and
white stays put; the share fades out near white, where the default look's
shoulder already squeezes the display, and a small tone step follows. Its scene
white for a raw is 2.0, measured on four dumps of two camera makes: another
camera may differ. `dehaze_contrast_led` (tones below scene white pulled down
by up to two stops, then a saturation lift) stays in the shader as the other
variant; `dehaze` swaps between them with one line. Negative amounts blend
toward a veil colour. The strengths are taste settings, not a measured match to
Lightroom. `slider_strips`
(an ignored test, see @crates/pipeline/live-tests/README.md) draws pictures of
one slider from a real raw for judging them.

**Capture sharpening** (`sharpen_ratio` in display.wgsl; Amount / Radius /
Masking, `params.sharpen`) is display-only: an unsharp mask on luminance whose
blur is a 3×3 binomial kernel stretched to the radius. The radius is in
photosites (Rust converts it to texture coordinates in `write_params`), and
the taps go through `sample_raw`, so it means the same at every zoom and
sharpens the full-resolution window when zoomed in. Masking holds it off flat
areas by edge strength measured as you see it: a Sobel gradient over
brightness after Exposure, gamma-encoded. So shadow grain, large next to tiny
linear values but small on screen, is spared, and a frame pushed up from
underexposure is judged like one exposed right. The result changes
brightness only and in the encoded values you see, the same amount added to
each channel after `display_encode`, as Lightroom's does, so colour noise
isn't sharpened along with it; where that would push a saturated or
near-clipped colour past 0 or 1, the colour is scaled to the new brightness
instead, which keeps its hue. The ratio has a soft limit (close to linear up
to about a stop, easing to ±2). The histogram ignores it, like the vignette.

**Noise reduction** (denoise.wgsl, a compute pass; Luminance / Color) runs
over what the display samples, not per fragment, so the centre pixel and
every one of sharpening's and Masking's taps are the same denoised pixels:
- **the full-resolution window**: `ensure_detail` demosaics it and
  `denoise_window` writes a denoised copy, which `sample_raw` reads. The
  window's size cap counts it once, so the window starts at the same zoom
  with noise reduction on or off; with it on the window is held twice, up to
  ~2 × 192 MB;
- **the working image**: `ensure_denoised` writes a denoised copy with its
  own mips (binding 4, `shown_img`), which is what every zoom below the
  window shows, and every zoom of a JPEG/TIFF/PNG or a non-Bayer raw, which
  have no window. On a raw its texels are half-resolution (each averages a
  2×2 quad), and the pass is told so (`DenoiseUniform::site`): reach and
  grain are set in photosites, so noise reduction looks the same either side
  of the window threshold. The Texture/Clarity/Dehaze pyramid stays the
  original.
Each is rebuilt only when a noise slider moves or its image changes, into
the same texture: on an RTX 2060 about 14 ms of GPU time for 12 MP, 27-35 ms
for the largest (24 MP) window (`denoise_pass_timing`), submitted without
waiting. A copy the GPU refuses leaves that image shown without noise
reduction, and isn't retried until a new photo (or window).
Luminance is a 5×5 bilateral filter on brightness one photosite apart,
weighted by difference in sqrt(brightness): these are the sensor's values,
and shot noise grows with the square root of the light, so grain is about
the same size at every level, specks at black included (a floor of 0.002
keeps them finite). Color averages each neighbour's colour (rgb over
brightness, so brightness is untouched) over 5×5 neighbours one photosite
apart, with rings 3 and then 5 apart fading in continuously past 25
(`DenoisePass::shape`), weighted by brightness and colour similarity so
colour doesn't cross an edge. A window keeps `WINDOW_PAD` (16 photosites)
beyond the visible area, so no tap is clamped at its edge. It is a filter,
not the AI denoise of #80.

**Calibrated against Lightroom** (`lightroom_detail_comparison`, an ignored
test): the same 2400×2400 photosites of JW's R5 frame `_T1A8902` (ISO 800)
through our pipeline and in his full-size Lightroom export (4:4:4, near
lossless), at Lightroom's raw defaults — Sharpening 40 / Radius 1 / Detail 25 /
Masking 0, Luminance 0, Color 25, which every one of his sidecars has. Ours
measured edge crispness 0.0794 against Lightroom's 0.0771, grain 0.0170
against 0.0180, colour speckle 0.0033 against 0.0033. That took
`SHARPEN_GAIN` (5.5: our unsharp mask needs that times Lightroom's number) and
`COLOR_NR_MIX` (25 is the full colour mix). Lightroom's sharpening Detail
slider and its noise Detail / Contrast / Smoothness have no counterpart, and
Luminance hasn't been compared (Lightroom's default is 0).

## Orientation

Applied in the shader by swizzling UVs, so rotation is free (no pixel copy).
The gotcha: **`RawImage.orientation` is `Normal` for CR3** — the real EXIF
orientation lives in the decoder's metadata. `load_image` reads it via
`exif_orientation()` (decoder → `raw_metadata` → `exif.orientation`), the same
source the import grid uses. The shader handles the full EXIF 1..8 set; the
display-aspect swap covers every quarter-turn (5/6/7/8).

## The demosaic (GPU, half-resolution)

`load_image` demosaics on the GPU: the Bayer plane of the visible frame (the
camera's default crop, not the sensor's masked border; #219) is uploaded as an
R16Uint texture and a WGSL compute pass (@crates/pipeline/src/shaders/demosaic.wgsl,
built once as `DemosaicPass`) collapses each 2×2 quad into one linear **sRGB**
pixel — black-level subtracted, white-balanced, put through the camera's colour
profile, written straight into the Rgba16Float working texture. ~950 ms of serial CPU work became a few ms of GPU time, and
the ~225 MB of transient CPU buffers per photo open are gone; `open_image` is
now dominated by the raw decode. The device requests
`max_texture_dimension_2d = 16384` (the default 8192 is narrower than a 45 MP
Bayer plane; `using_resolution` keeps software adapters working, and takes the
adapter's own limit, which `Viewport::max_texture_side` reports). Linear-DNG
RGB raws (`cpp > 1`) are rejected honestly rather than demosaiced to garbage.

**Non-raw images** (JPEG/TIFF/PNG) reach the same working texture without the
demosaic. `load_decoded_image` uploads the decoded pixels as stored, up to 8 MiB
of rows at a time, through one reusable band texture (Rgba8Uint, or Rgba16Uint
for a 16-bit file: formats every wgpu device has, so nothing optional such as
16-bit normalised textures is required), and a compute pass
(@crates/pipeline/src/shaders/convert.wgsl) writes each band into mip 0 of the
Rgba16Float working texture as linear light. The shader applies the sRGB curve
to the integers at either depth, and alpha is carried as it is. It does not
leave the 8-bit curve to the texture unit (an Rgba8UnormSrgb band): that decode
is only as exact as the card makes it, and on the RTX 2060 it comes out coarser
than f16 near black (code 1 off by 0.55%). No table and no copy of the whole
image in another format is held; the upload is submitted without waiting, and
the mip chain's wait covers the GPU finishing it. A texture the GPU will not
give fails that open and nothing else: sizes are checked against
`max_texture_side` before anything is made (a non-raw wider than it is shrunk
by `decode_rgb_image`, a raw is refused), and every allocation sits in an error
scope (`allocate_texture`) because an uncaptured GPU error marks the whole
viewport lost.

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
the file: the profile is baked into the working image at load.

A raw opens with **Adobe Standard** when it is installed for the camera
(`color::DEFAULT_PROFILE`; Lightroom's own default), else the camera's matrix,
which is also what "Camera neutral" asks for by name. The default never waits
for the startup scan of every profile: before the index is ready it reads the
camera's Adobe Standard directly from where Adobe installs it
(`dcp::adobe_standard_direct`), and if even that fails the photo renders with
the camera's matrix and that decode is marked provisional, so the decode
store doesn't keep it. A DCP carries a tungsten and a daylight calibration;
`ColorProfile::from_dcp_for_light` blends the two (matrices and hue/saturation
maps, linear in mireds) for the shot's light from `color::daylight_weight`, as
the DNG spec does.

## The default look (display encode)

A raw has no look of its own, and shown through a plain gamma it reads duller
and darker than Lightroom shows it (JW, 2026-08-23; todo #167). So the last
step of the display and histogram shaders, `display_encode` in
@crates/pipeline/src/shaders/pipeline_common.wgsl, applies **Lightroom's default
rendering, measured**: a curve from scene-linear to display-linear luminance
that lifts the midtones about a stop and rolls roughly 1.3 stops of highlight
headroom smoothly into white instead of clipping it (a bright sky stays blue).
It runs after every edit, in linear ProPhoto with the hue kept (the DNG SDK's
`RefBaselineRGBTone`), then the sRGB encode. Only for a raw whose profile has no
tone curve of its own (`geom.w` bit 5, `gets_base_look`): Adobe Standard and
the camera's matrix get it; Camera Standard and the other camera-matching
DCPs carry their own curve, which the demosaic already applies. A JPEG is
decoded with the sRGB curve and round-trips exactly. Below 2^-8 the curve is a
straight line through black (the export's data there was noise).

Every raw changes look with this, including photos already edited under the
old one: one brightened to make up for the dull look will now be about a stop
too bright. No migration (JW, 2026-08-29: "I haven't edited much"). The Highlights/Shadows/Whites/Blacks weights were tuned under the
plain gamma and haven't been re-tuned. The profile's `BaselineExposureOffset`
and `DefaultBlackRender` are read (`Dcp`) but not applied: the measured curve
already holds the R5's baseline, and another camera needs its own measurement.

The curve is @crates/pipeline/src/base_tone.rs, fitted by
`examples/lr_calibrate.rs` from a Lightroom export of one R5 frame, matched
percentile by percentile against our linear Adobe Standard render (so no pixel
has to line up); it includes the R5's baseline exposure. On that frame: mean
brightness today 83, the new look 104, Lightroom 101 (0-255); saturation 0.357
against Lightroom's 0.356, a little lower in the brightest areas. Adobe's older
default curve (DNG SDK `acr3_default`, @crates/pipeline/src/acr3_curve.rs) is
kept for comparison: it measured further from Lightroom than this one.
`the_default_look_on_the_gpu_matches_the_cpu` pins the shader to the CPU twin.

The tables reach the GPU as a read-only storage buffer, indexed by hand rather
than sampled — hardware filter weights carry few fractional bits and vary by
vendor, so a sampler would only approximate the CPU path and the parity test
would have to be loosened past usefulness. Both paths share
`ColorProfile::apply`, and `gpu_matches_cpu_through_every_adobe_profile` compares
every pixel of a real raw (worst channel difference 0.0019 on an R5, 0.0005 on a
5D Mark III — f16 storage rounding, not disagreement).

Read @docs/design/color-profiles.md before touching any of this: it records
three traps that shipped-looking-plausible in the first attempt, including that
`RawImage::xyz_to_cam` is vestigial in rawler 0.8.0 and returns all-NaN.

The quad-collapse is simple (not AMaZE/RCD-grade interpolation) and is the
whole-image working texture: what fit view, the context panes, the histogram
and the blur pyramid all read. Parity with the CPU reference is enforced by
tests (`cargo test -p storylight-pipeline`; set `STORYLIGHT_TEST_RAW` to also
run the real-file parity test, which agrees within one f16 ulp).

## Full resolution on demand (zoom)

Zoomed in, the half-resolution working image would be stretched: at the
deepest zoom one of its pixels covered several screen pixels, and the photo
looked soft however sharp it was. So for a 2×2 Bayer sensor (`is_bayer_2x2`)
the
**Bayer plane stays on the GPU** with the image (`ImagePlane::sensor`, ~93 MB
for 45 MP), and any pane that enlarges the working image past 1:1 gets its
visible area demosaiced at **full resolution** by a second entry point,
`demosaic_full_cs` (Malvar-He-Cutler 5×5 interpolation, then the same `develop`
colour chain as the half-res pass). X-Trans, four-colour and monochrome raws get
no full-resolution window; note that their working image is no better, since
the half-res pass also assumes a 2×2 Bayer quad (they are not demosaiced
correctly at any zoom yet).

**Two demosaics in the window (#711, #76).** The window is demosaiced by `Viewport::demosaic_method`: Malvar-He-Cutler
(`demosaic_full_cs`, the standard method) or **RCD** (Ratio Corrected Demosaicing, `rcd.rs` on the CPU and the
`rcd_*_cs` entry points in demosaic.wgsl, ported from Luis Sanz Rodriguez's GPL-3.0 code). RCD is cleaner at fine detail
and has less false colour (10-17% lower on JW's gate frames) and no maze patterns at high ISO. The gate measured it 3-6%
softer, on the demosaic alone, before the colour matrix and the tone curve; through the real pipeline (board 874) it is not
softer in the output (sharp ratio to Malvar-He-Cutler 0.99-1.02). So the **matched sharpening** that was fitted to the gate
(a 3×3 unsharp mask on luma only, so it cannot bring the false colour back) is **off**: `RCD_MATCH_AMOUNT` is 0 (Tech Lead,
board 900), because 0.5 over-sharpened and added noise in flat areas. The pass stays, and an amount of 0 skips it; the user's
Sharpening sliders apply as before. RCD is seven dispatches over a *band* of the window at a
time (`encode_rcd`, `rcd_bands`: f32 buffers for the mosaic, the direction scores and the green, red and blue planes, about
40 MB at most), each band cut with RCD's footprint (`rcd::FOOTPRINT`, 9 photosites) of extra rows each side, so the bands join
with no seam; the window's own outer 9 photosites are Malvar-He-Cutler, which is why `WINDOW_PAD` is 16 + 9: no display tap
reads that rim. A float mosaic (an HDR merge) is always Malvar-He-Cutler: its values pass 1.0 and RCD's 0..1 maths would clip
them. The mosaic is white balanced and scaled by the largest gain before RCD and unscaled after, so the chain after it
(`develop`) is unchanged. A change of the method builds the window again (`Detail::method`).
Which consumer uses which: the 100% window of Develop (`rcd_develop`), of preview-view and full-view (`rcd_preview_view`, via
`develop_window`) and a full-size export or one larger (`rcd_export`, `export_rgb8`); thumbnails, rendered previews, fit views
and exports smaller than full size never change (the half-resolution 2×2 collapse). On JW's RTX 2060, a 45 MP frame at 100%:
the window builds in 3.6 ms with Malvar-He-Cutler and 23 ms with RCD (+20 ms, so no progressive swap), a pan rebuild 3.7 and 19
ms, and the full-size export takes 242 and 237 ms.

- `render` works out each pane's magnification (screen px per working px) and,
  through `FrameGeometry` (a mirror of the display shader's crop / straighten /
  flip / orientation mapping), which part of the image it shows.
- `ensure_detail` keeps one window (`Detail`) covering every enlarged pane,
  built with `DETAIL_MARGIN` (12.5% per side) to spare. It is reused while it
  covers the view and is at most four times its area (`reuse_window`), so a pan
  reuses it and each zoom in rebuilds a smaller one. The old window is dropped
  and a non-blocking poll retires it before the new one is allocated, so the
  two usually don't coexist (if the last frame is still on the GPU, the old
  one outlives it by that frame). A window is capped at `DETAIL_MAX_PX`
  (24 MP, ~192 MB): near the cap its margin shrinks to fit (`detail_rect`),
  and if not even `DETAIL_MIN_MARGIN` (3%) fits, the pane shows the working
  image rather than a window every pan would rebuild. The allocation runs in a
  wgpu error scope (`allocate_window`); a refused size is remembered for the
  image (`detail_refused`) and not retried, and the pane shows the working
  image. It is
  dropped when nothing on screen enlarges the working image — usually fit
  view, but fit itself can enlarge (a crop, a small raw, a 5K display).
- The display shader's `sample_raw` reads the pixel from that window where
  `params.detail` covers it, else from the working image. Texture, Clarity,
  Dehaze and Encrisp keep reading the working image's pyramid, at their base
  LODs plus `view_lod`, which is 0 wherever a window is used (the working image
  is enlarged there), so their radii are in image space. Their *strength* is
  not quite zoom-independent: the local-contrast ratio divides the pixel by its
  blur, and a full-resolution pixel carries more fine detail and noise than a
  half-res one, so Texture in particular grows a little stronger past the 1:1
  switch.
- Tests: `gpu_rcd_matches_the_cpu_port` (the RCD passes against `rcd::rcd` and `rcd::match_sharpen`, every CFA, an odd
  window origin, one band and bands of 16 rows), `the_matched_sharpening_changes_luma_and_never_chroma`,
  `gpu_full_demosaic_matches_cpu_math` (GPU vs a CPU mirror, every CFA,
  edges and an offset window), `full_and_half_resolution_agree_on_flat_colour`
  (zooming changes detail, not the picture), `a_pane_window_maps_to_the_image_area_it_shows`,
  `the_full_resolution_window_follows_the_zoom`,
  `a_big_window_shrinks_its_margin_to_fit_the_cap`,
  `a_refused_window_is_none_not_a_panic`,
  `only_a_bayer_mosaic_is_demosaiced_at_full_resolution`,
  `display_pipeline_matches_its_bind_layout`. Not tested: `sample_raw`'s rect
  mapping in a real render, or the window being built on the render thread
  (TODO #166).

The CPU `demosaic_half` remains `pub` because `slcli` reuses it for
contact-sheet tiles; its math and the shader's must stay in lockstep.

## Working at the size you see

This section describes what is built and adds no rules. The idea behind it is
@CODING.md "Engineering standards".

**What the preview does.** No screen-sized, edited copy of the photo is made.
`load_decoded` (a raw) and `load_decoded_image` (a JPEG/TIFF/PNG) each build the
pyramid once, from the working image's *unedited* pixels (the half-resolution
image of a Bayer raw's visible frame, the picture itself otherwise, shrunk only
if too wide for the card). The display shader then
runs once per screen pixel: it reads the pyramid at the level the screen needs,
runs the per-pixel stages on that value, and reads further levels for the
stages that look at neighbours. On a 2×2 Bayer raw, the full-resolution window
supplies the pixel instead once a pane enlarges the working image, unless the
24 MP cap on the window leaves it no room. So the display work follows the
screen's size, not the photo's, with two passes at working-image size. With
noise reduction on, a denoised copy of the working image (with its own mips) is
made, rebuilt when a noise slider moves, and read for the pixel itself outside
the window; the pyramid that Texture, Clarity and Dehaze read stays the unedited
one. The histogram is the other (below).

Because the per-pixel stages run on the averaged pixel, the result is the edit
of the average, not the average of the edits. For the two linear stages on their
own, white balance and exposure, these are the same. For the others they agree
where the area under a screen pixel is smooth and differ where it is not: a
small bright highlight averaged first and clipped after is not what clipping
first and averaging after gives. This is read from the code, not measured.

| Stage | Kind | What its size is measured in today |
|---|---|---|
| Camera white balance, highlight reconstruction, colour profile (in the demosaic) | per pixel | Done before the pyramid is built, so every level averages finished pixels |
| White balance Temp/Tint, Exposure | per pixel, linear | Nothing: the same at any size |
| Whites, Blacks, Contrast, the parametric curve, Vibrance, Saturation, the default look | per pixel | Nothing; close at any size, not exact (above) |
| Highlights, Shadows | per pixel gain, weighed by a neighbourhood | The base plane (above): 1.5% of the long side on a plane of at most 1024 px, the same at any zoom, built once per photo |
| Vignette | per pixel | Position in the cropped frame, a fraction of it |
| Crop, straighten, flips, orientation | geometry | Fractions of the frame and degrees; straighten is resampled by the sampler at the screen's level |
| Texture | neighbourhood | Blur is the pyramid at level 2 plus `view_lod`: 4 working-image pixels at 1:1 and above, and 4 screen pixels below it (so it grows in the photo as you zoom out), until the picture is shown 64 times smaller |
| Clarity | neighbourhood | The same at level 5: 32 working-image pixels at 1:1 and above, 32 screen pixels below it, until the picture is shown 8 times smaller |
| Dehaze (either sign) | per pixel, plus a neighbourhood share | The veil and tone step are per pixel; the local-contrast share uses Clarity's blur |
| Encrisp | neighbourhood | Fixed levels 6, 3 and 1 (64, 8 and 2 working-image pixels) at every zoom; its Clarity share follows Clarity |
| Capture sharpening | neighbourhood | Photosites (pixels, for a non-raw), the same at every zoom: at fit view its taps fall closer than a screen pixel and it shows little |
| Noise reduction (Luminance, Color) | neighbourhood, a separate pass over the working image | Photosites; the UI says to judge it zoomed in |

Four units are in use, then: photosites (sharpening, noise reduction),
working-image pixels (Encrisp, Texture and Clarity at 1:1 and above),
screen pixels (Texture and Clarity below 1:1) and fractions of the frame
(vignette, crop). "1:1" in this file and the code is one screen pixel per
working-image pixel, which on a raw is two photosites wide: 50% of the sensor's
resolution. A photographer's 100% is twice that magnification. A 4096 px working
image shown 1400 px wide (`view_lod` about 1.55) has Clarity's blur at 32 screen
pixels, 2.3% of the frame's width; at 1:1 it is 32 working-image pixels, 0.8%.
So a fit-view preview does not predict a larger render of Texture, Clarity or
Dehaze's local share, nor of sharpening or noise reduction; for the
per-pixel stages and the geometry it does, as closely as the paragraph above
allows.

The histogram does not follow the screen either: it counts the working image's
pixels inside the crop, at their base level, whatever is shown, and leaves out
sharpening, noise reduction and vignette (`histogram` in lib.rs,
`histogram.wgsl`).

**What is and is not built for export.**
- Built: the stored edit. `DevelopEdit` (@app/src-tauri/src/main.rs) is stored as
  JSON in `develop_edits.params` and mirrored to the sidecar as
  `storylight:Params` (@docs/architecture/data.md). Nothing in it depends on the
  preview's pixels.
  Remove's spots (`removals`, #913) ride in it but are never written as Lightroom RetouchAreas: Lightroom cannot redo our fill
  (@docs/design/remove.md).
- The numbers alone do not fix the picture. Replaying them also needs the Adobe
  `.dcp` profile the edit names or, when it names none, Adobe Standard if that
  machine has it installed (a missing one falls back to the camera's matrix); the
  per-file defaults, because sharpening and
  colour noise reduction stored as unset mean 40 and 25 for a raw and 0 for
  anything else; and this shader, since `params_version` is always 1 and
  nothing stamps which render an edit was made under.
- Not built: export of edited pixels (TODO #84). `render_frames` (MCP) writes
  the camera's own rendition (a raw's embedded JPEG, or a JPEG/TIFF/PNG itself)
  at the size asked for, never enlarged, and applies no Develop edit. The design
  intent is that export runs this same shader at full resolution
  (@docs/design/mutations-refactor.md, "Shader vs export").
- Only the demosaic stages (row 1) and the default look have CPU versions (the
  demosaic is kept for `slcli` and for the parity tests); every other stage in
  the table exists only as WGSL. The one fallback is Windows' software DX12
  adapter (WARP), which the app flags in its log. The backend is DX12 only, the
  display shader renders offscreen only in tests, and `Viewport::new` needs a
  Win32 window handle. With no adapter there is no viewport: the render thread
  answers `viewport not ready` and Develop cannot open a photo.

## What Develop cannot do yet

(Edits *do* persist now — per photo in the catalog, saved on slider release,
restored before first paint, mirrored to XMP; see @docs/architecture/data.md.)

- Crop, rotate, straighten and flip **are built** (2026-08-23, @TODO.md
  #143/#144; `set_crop_tool`, `PipelineParams::straighten`/`effective_crop`),
  and the overlay fork #142 is settled: overlays draw in the wgpu layer, pointer
  input is forwarded from `viewport_wndproc`. Still missing: perspective (#145),
  masks and HDR merge (@docs/SPEC.md §6–8, todo #145–#152, design in
  @docs/design/masking.md). No geometry-parameter hash exists yet;
  @docs/design/masking.md recommendation 6 wants one before AI-mask embeddings
  are cached.
- Lightroom's default for cameras other than the R5: the default look was
  measured on one R5 frame (see "The default look" above).
