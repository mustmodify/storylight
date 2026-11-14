# HSL and colour grading in Develop (#79, step 1: the design)

**Status:** plan for the Tech Lead's OK, 2026-11-08 (Dev-2). Nothing is built. JW said yes to 171 ("sure"), so #79 is HIGH.
The data below was read from a **backup copy** of JW's Lightroom catalog (`Backups\pre-fix5-2026-11-08\...-v13-5.lrcat`, a closed file),
opened `mode=ro&immutable=1` and never written; the live catalog is open in Lightroom and was not touched. The extract and the
scripts are in `E:\research\79` (outside git). Counts only here: nothing from the sensitive folders is named.

## 1. How JW used HSL and colour grading in Lightroom

The catalog holds 78,122 originals (virtual copies left out), 76,237 with a develop-settings blob.

| | Photos | Share |
|---|---|---|
| HSL, any of the 24 sliders not zero | 374 | 0.5 % |
| Colour grading, any wheel, luminance or balance not zero | 121 | 0.2 % |
| Legacy Split Toning with a saturation | 132 | 0.2 % |
| Point Colour | 1 | 0.0 % |
| None of the three | 75,851 | 99.5 % |

JW barely edits colour by hand. Most of the numbers above are **one preset he applied once**:

- **Preset "PE01" (July 2022, 98 raws, all from one import):** the same 22 HSL sliders on every photo (97 of 98 identical), a midtone
  grade (hue 351, saturation 9) and a legacy split tone (shadows hue 101, saturation 0; highlights hue 192, saturation 4). It is 97 of the
  121 colour-grading photos and 97 of the 132 split-toning photos. The other 24 grading photos carry scattered values (a shadow, global or
  highlight wheel, a few hues and saturations): by hand, colour grading is close to unused. Its history has 2 "Enable Color Grading" steps,
  4 "Shadow Split" and 2 "Split Tone" steps.

**By hand, HSL: 167 photos** (non-zero today, not the 22-slider preset; 181 have an HSL slider step in their history). Where and when:
2021 66, 2022 53, 2023 15, 2025 10, 2026 16, 2018 5. 142 of the 167 are on the M: archive (counts only; no names or paths here); 25 are
on `E:\Photography`, mostly one studio shoot (Creative Photo Shoot 2, 10 frames, 2026-03-07).

What he did:

- **Small and few.** 84 of the 167 use only one or two sliders. Slider size: median 27, 90th percentile 96, maximum 100 (of 100).
- **Saturation is the slider he moves** (298 of 570 hand steps; hue 145; luminance 127), and **four bands are three quarters of the use**:
  Green 113, Red 111, Yellow 108, Orange 101 steps (Blue 53, Aqua 32, Purple 31, Magenta 21). Those are skin and foliage.
- **The direction is mostly "take it down":**

| Band | Saturation (n, median, share positive) | Luminance (n, median, share positive) | Hue (n, median) |
|---|---|---|---|
| Red | 52, -20, 19 % | 17, +16, 76 % | 40, +22 |
| Orange | 54, -18, 26 % | 23, -6, 43 % | 19, +2 |
| Yellow | 51, -17, 33 % | 17, -40, 12 % | 23, +15 |
| Green | 47, -29, 11 % | 35, -40, 11 % | 20, +2.5 |
| Aqua | 12, -9.5, 42 % | 6, -16.5, 33 % | 8, -4.5 |
| Blue | 31, +23, 68 % | 10, -35.5, 20 % | 7, -8 |
| Purple | 18, -8.5, 39 % | 9, -15, 22 % | 6, +11.5 |
| Magenta | 14, -40, 14 % | 3, -18, 33 % | 4, +49.5 |

  Reading: pull the yellow, green, orange and red saturation down (skin and foliage too hot), darken green, yellow and blue
  (foliage and sky), push blue saturation up, and nudge red hue. That fits what JW found in 2026-11-01: HSL was a **corrective**
  tool, coarser than he expected, not a fine-grained one. (This is my reading of the numbers; he has not been asked.)
- **Six examples** (non-sensitive, `E:\Photography`; values in Lightroom units):
  1. Creative Photo Shoot 2, `_T1A9251`: Yellow Sat -20.
  2. Creative Photo Shoot 2, `_T1A9117`: Yellow Sat -15, Green Sat -12.
  3. Creative Photo Shoot 2, `_T1A8997`: Yellow Sat +11, Blue Sat +4, Purple Sat -44, Magenta Sat -8.
  4. Creative Photo Shoot 2, `_T1A9163`: Green Sat -10, Aqua Sat -15, Purple Sat -8.
  5. Aruba, `_GP_1160-HDR.dng`: Green Hue +34, Sat +60, Lum +51 (a lush-green boost on an HDR).
  6. Willow Ramble 46, `_T1A7722`: Aqua, Blue and Purple Lum -100 (darken the night sky), Aqua Sat +24, Aqua Hue -2, Blue Hue -8.

**What this says about the work.** JW's own use is small (0.5 % of photos, a few hundred in five years), so the value of this feature is
less his habit than the **built-in vibes** it unlocks: 51 % of Lightroom's shipped presets use HSL and 56 % colour grading
(`docs/design/builtin-vibes-research.md`), and #828 slice 2 (split toning, teal and orange, seasons, skin tones) needs both. The use he does
have is saturation first, on the warm and green bands, so the saturation row has to be right before the hue and luminance rows are polished.

## 2. Lightroom's semantics, and what has to be measured

The setting names are confirmed in his catalog (`Adobe_imageDevelopSettings.text`): `HueAdjustmentRed` ... `Magenta`,
`SaturationAdjustment*`, `LuminanceAdjustment*` (24), `ColorGrade{Shadow,Midtone,Highlight,Global}{Hue,Sat,Lum}`, `ColorGradeBlending`
(default 50), and the legacy `SplitToningShadowHue/Saturation`, `SplitToningHighlightHue/Saturation`, `SplitToningBalance`.
`ColorGradeBalance` is a documented control; no photo of his has it non-zero, so its XMP key is unverified here.

What to match (from Adobe's behaviour as I know it; **the numbers marked "calibrate" are not known and are measured, not assumed**):

- **HSL, 8 bands** (Red, Orange, Yellow, Green, Aqua, Blue, Purple, Magenta), each Hue, Saturation, Luminance, all -100..100, default 0.
  A pixel's hue weights the bands by smooth, overlapping band functions that sum to one, so equal values on all eight bands move
  everything the same. *Calibrate:* the band centres (about 0, 30, 60, 120, 180, 240, 270, 310 degrees is the usual reading, not verified),
  the overlap shape, the maximum hue shift at 100 (tens of degrees per band), how Saturation -100 and +100 scale chroma, and whether Luminance
  works on lightness or on exposure of the band. Saturation also fades for a pixel that is nearly grey.
- **Colour grading:** three wheels (Shadows, Midtones, Highlights) and a Global wheel. Each: Hue 0..360, Saturation 0..100, Luminance
  -100..100. Plus **Blending** 0..100 (default 50: how much the shadow, midtone and highlight ranges overlap) and **Balance** -100..100
  (moves the boundary toward shadows or highlights). A wheel tints its range toward its hue by its saturation; the Luminance slider lifts or
  lowers that range. *Calibrate:* the range functions on the pixel's luminance, the tint strength per unit of Saturation, how Blending
  and Balance reshape the ranges, and whether the tint keeps the pixel's own luminance.
- **Legacy Split Toning** (older settings, 132 photos of his): Shadow and Highlight hue and saturation plus Balance. It maps to the Shadows
  and Highlights wheels (with the same hue and saturation units) and Balance; import it as colour grading, never write it.
- Not in this item: Point Colour (1 photo), the B&W mixer (`GrayMixer*`).

## 3. Where it sits in our pipeline

The colour stage today (`pipeline_common.wgsl`): `graded_color` is white balance, exposure, tone, contrast, (a JPEG's parametric curve),
texture and clarity, dehaze, Encrisp, then `color_boost` (Vibrance and Saturation); a raw then goes through `display_encode`: the default look
(`rgb_tone`), the Light sliders as a neutral lift, `lr_colour` (Vibrance and Saturation, Lightroom's measured effect after the look, #543), the
parametric curve, and sRGB. The histogram shares both functions, so it cannot drift from the screen.

**Recommendation:** put HSL and then colour grading **at the same place as Vibrance and Saturation**: after `lr_colour` for a raw (display
referred, after the look) and after `color_boost` for a non-raw, before the parametric curve. Reasons: Lightroom's own colour sliders were
measured there (#543), HSL acts on the colour the person sees, and doing them in display colour makes a band's hue stable against the look.
Order between them: Saturation and Vibrance first, then HSL, then grading (grading tints what HSL left). **This order is a guess to confirm
by measurement** (section 5): a pair of Lightroom exports of one frame with only HSL on, and one with only grading on, settles whether the
effect is before or after the look.

Implementation of the maths (ours, matched to the measured Lightroom response afterwards): convert the display colour to OKLCH, weight the eight
bands by raised-cosine functions of the hue angle (sum to one), shift hue, scale chroma, scale lightness by each band's weighted values; for
grading, weight Shadows, Midtones, Highlights by smooth functions of OKLab lightness (with Blending and Balance in the widths and the pivot),
and add each wheel's tint as an offset in a/b scaled by its saturation, plus its lightness lift. A CPU mirror in Rust (like `masks.rs`) pins the
shader. With every slider at zero the pass is skipped by a flag in the uniform, so an untouched photo costs nothing.

## 4. Data model

- **`DevelopEdit` (app `main.rs`) and `PipelineParams`:** 24 HSL values as `hsl_hue_red` ... `hsl_lum_magenta` (Lightroom's -100..100, default 0);
  colour grading as `grade_shadows_hue|sat|lum`, `grade_midtones_...`, `grade_highlights_...`, `grade_global_...` (hue 0..360, saturation 0..100,
  luminance -100..100, default 0), `grade_blending` (0..100, default 50), `grade_balance` (-100..100, default 0). 38 flat keys, like every other
  slider; `develop_get`, `develop_set`, paste groups (`ui/paste.js`: HSL and Grading join the "colour" group or get groups of their own),
  undo, and the settings table (`mutations/develop.rs`, `SLIDER_GROUPS` and the ranges) learn them; `develop_edit_keys_exist` pins the names.
- **Uniform buffer:** 11 more `vec4` rows after the current ones (3 x 2 for the HSL values, 4 for the wheels, 1 for blending, balance and the
  skip flag); `PARAMS_FLOATS` and the Rust packing in `lib.rs` (the `data` array) move together, and the histogram shader reads the same struct.
- **Masks:** Lightroom lets masks carry colour grading in newer versions; not in this item. The slider set a mask carries (`MaskBlock`) can
  take them in a later slice, once the global ones are right.
- **Vibes:** `look::measure` already measures the cast and the chroma; a vibe stored as absolute or relative values (#685) gains the two groups
  as 38 more numbers. That is #828 slice 2's job.

## 5. Cost, and how it gets matched to Lightroom

- **GPU cost (estimate, not measured: JW's Storylight is open, so no GPU work today):** the pass is about 120 to 150 ALU operations a pixel
  (two 3x3 matrices, three cube roots, an `atan2` or a dot with eight direction vectors, eight band weights, three zone weights). At the
  fit view (about 0.5 MP) that is far under 0.1 ms on the 2060; at a 45 MP export about 5 to 10 ms of the frame's render, which is small
  next to the pipeline. The budget the Tech Lead set (one pass at the fit view under 1 ms) has a large margin; it is **measured in slice 1** with the
  same method as the other passes (a pipeline example, release, 1:1 windows) and skipped entirely when every slider is zero.
- **Matching Lightroom (one list with #895):** a synthetic **hue sweep TIFF** (every hue at several saturations and lightnesses; I generate
  it) loaded into Lightroom with only HSL set, and exported at full quality:
  - for each of Hue, Saturation, Luminance: one export with the eight sliders alternating +100 / -100, and one all +100. The alternating one
    shows the crossover between neighbouring bands (width and shape of the weights); the all-+100 one shows the response at each band's
    centre. That is six exports for the whole HSL panel.
  - for colour grading: a grey ramp with colour patches, one export per wheel at Saturation 100 and a hue of 0 / 120 / 240 (to read the
    range functions), plus Blending 0 / 100 and Balance -100 / +100: about a dozen.
  - one real frame with only HSL on and one with only grading on, to settle the order in section 3.
  JW does the exports (it is Lightroom's own render); the fit is `tools/lr-calibration` territory (like #543). Without them the slice ships with the
  model above and an honest note that the bands are our approximation; the look has to be checked by JW's eye either way.

## 6. XMP round trip

`crates/catalog/src/xmp.rs`: `CRS_MAPPED` holds the sliders that are read **and** written; `CRS_IMPORT_ONLY` those only read. Both groups here are in
Lightroom's own units, so they go in `CRS_MAPPED` like Vibrance and Saturation:

- **Read and write:** `crs:HueAdjustment<Band>`, `crs:SaturationAdjustment<Band>`, `crs:LuminanceAdjustment<Band>` (24), `crs:ColorGrade{Shadow,
  Midtone,Highlight,Global}{Hue,Sat,Lum}` (12), `crs:ColorGradeBlending`, `crs:ColorGradeBalance`.
- **Read only:** `crs:SplitToning*` (mapped to the Shadows and Highlights wheels and Balance). We never write the legacy keys; Lightroom reads
  the new ones.
- Our values win over Lightroom's when both are there (the existing rule: `storylight:Params` first); the "approximate by construction" note on
  imported `crs` values applies here too: the same numbers do not give the same picture until the bands are calibrated.
- Tests, like the existing sidecar tests: write ours then read it back; a foreign sidecar's other keys survive; a sidecar with only legacy split
  toning reads as the wheels; default values (Blending 50, the rest 0) are not written.

## 7. The slices, and who does what

1. **Pipeline (one dev):** `PipelineParams`, the uniform rows, the shader pass in both `graded_color`/`display_encode` and the histogram, the CPU mirror
   and its test, the GPU slider-table rows, the cost measurement. No UI, no catalog. Look change: only when a value is set.
2. **Keys and tools (the other dev, in parallel once the key names are agreed):** `DevelopEdit`, `develop_get/set`, paste groups, the MCP schema
   (`tools.json`), the settings table, `develop_edit_keys_exist`, undo.
3. **XMP:** read, write, the tests above (`xmp.rs`).
4. **UI:** a "Colour mixer" card (eight colour chips, then Hue, Saturation, Luminance for the chosen one, a Reset) and a "Colour grading" card (three
   wheels and Global, Blending, Balance) in the colour tab; ui-smoke checks. JW checks the look by eye.
5. **Calibration:** the Lightroom exports (#895), the fit, and a before/after page for JW; the band centres and weights change if the fit says so.
6. **Vibes (#828 slice 2):** the measure and the built-ins.
7. **Masks:** optional, later.

Slices 1 and 2 split between Dev-1 and Dev-2 after the plan is OK'd; 3 and 4 follow; 5 waits for JW's exports.

## 8. What I need from the Tech Lead

1. **OK on the placement** (with Vibrance and Saturation, HSL then grading, display colour, order to be confirmed by exports) and on the OKLCH model with
   calibration afterwards, rather than waiting for exports before the first slice.
2. **Add the HSL and grading exports to #895** (the hue sweep TIFF is mine to make): about 20 exports in all, or fewer if JW prefers a smaller first set (the six HSL
   exports first).
3. **Whether JW's own use justifies the UI size.** His hand use is 0.5 % of photos, mostly saturation on the warm and green bands; the stronger case is the
   vibes. If the UI should start smaller, the saturation row of the eight bands plus the three wheels is the part with evidence behind it.
