# Presets that save the look, not the slider positions (#685)

Status: design, Tech Lead, 2026-09-26. Not built. "Preset" is a working name; JW
is choosing a new one.

## What JW asked for

> "the problem with that is that it won't always be warmth +10 -- might be +14
> based on the photo. So what will you save to get to the same color -- uh --
> warmth etc?" ... "Yeah saving where the sliders go isn't good enough. Even if
> LR does it that way."

Today a preset (#649, `mutations/preset.rs`) stores slider values and pastes them.
The same Temp on a photo shot under shade and one shot at sunset gives two
different colours. JW wants the result to match: the preset remembers what the
source photo **looks like** after its edit. Applying it works out, for each photo,
the slider values that make that photo look like that.

## The idea in one paragraph

Saving measures the source photo's **developed** picture: its colour cast, its
brightness distribution and its colourfulness. Those measurements are the
**targets**, and the preset stores them. Applying renders each target photo small
with candidate settings, measures the same numbers, and adjusts the sliders until
the numbers match (the **solve**). Groups that describe the lens, the sensor or
the framing rather than the look stay **absolute**: they are copied as numbers,
as today.

Auto (#71) and the white-balance eyedropper (#648) are the same machine with other
targets. Auto's come from a fit to good edits; the eyedropper's is "this patch is
grey". So the solver is built once (`look::measure` and `look::solve`), and Auto
step 2 reuses it.

## What each group saves

| Group | Matched or absolute | Target (measured on the source's developed picture) | Sliders solved |
|---|---|---|---|
| Colour: white balance | matched | the **cast**: the mean chromaticity (a*, b* in CIELAB) of the low-chroma mid-tone pixels, the same weighting as LightCraft's auto-WB measure (`auto.rs:146-179`, lightcraft-comparison.md). A white dress or grey road should land at the same tint in both photos. | Temp, Tint |
| Colour: strength | matched | mean chroma and the 90th-percentile chroma of the result | Saturation (mean), Vibrance (low-chroma lift, read from the p90/mean ratio) |
| Colour: profile | absolute | | copied |
| Light | matched | the luminance **distribution** of the result: L* at the 1, 5, 10, 25, 50, 75, 90, 95 and 99th percentiles, plus the clipped-white share. With a judged face in both photos, the face's mean L* replaces the 50th percentile as the brightness target (portraits match on the face; the album agent's item 3). | Exposure, Contrast, Highlights, Shadows, Whites, Blacks |
| Light: tone curve | absolute | the curve is a deliberate shape; the Light sliders are solved with it on | copied |
| Effects: texture, clarity, dehaze, encrisp | absolute | local-contrast strengths, not a measurable end state | copied |
| Effects: vignette | absolute | | copied |
| Detail: sharpening, noise reduction | absolute | belongs to the lens, the sensor and the ISO, not the look | copied |
| Geometry | absolute, off by default | | copied when ticked |
| Masks | absolute, off by default | a mask is drawn around something in one photo | copied when ticked; adaptive masks (E5) come later |

Why these targets: the cast, the luminance percentiles and the chroma are what
people mean by "the same colour, the same brightness, the same punch", and they
can be measured on a small picture in about a millisecond. They ignore *where*
things are in the frame, so they carry across different compositions.

## The solve

For each target photo:

1. Decode it once (as `export::develop_with` does) and load it into the engine.
2. Start from the photo's own settings with the **matched groups reset to neutral**,
   so its old Light and Colour values don't leak in, and the preset's absolute
   values applied.
3. Render a small picture (`Viewport::export_fit_rgb8(512)`) with candidate
   settings and measure the targets on it. All measuring is in display-referred
   sRGB converted to CIELAB, the space the eye judges in.
4. Solve in order, each step holding the earlier ones fixed:
   1. **White balance:** Temp and Tint by a 2-D secant (Newton with finite
      differences) on the cast; about 4 renders. The colour strength depends on it,
      and the brightness hardly does.
   2. **Exposure:** a 1-D search on the 50th percentile (or the face). It starts
      from #71's log-mean estimate; about 4 renders.
   3. **The other five Light sliders:** coordinate descent on the summed squared
      L* error over the nine percentiles, Whites and Blacks on the ends,
      Highlights and Shadows on the 75/90 and 10/25 points, and Contrast on the
      spread. Two or three passes; about 20 renders.
   4. **Colour strength:** Saturation, then Vibrance; about 6 renders.
5. Clamp everything to the slider ranges. Record the **residual**, how far the
   result still is from the targets, as the mean ΔE76 of a target patch set. Large
   residuals happen when a photo can't be pushed there (a night shot given a noon
   look), and they are reported, not hidden.
6. Optional final pass: render once at 512 again and confirm the solved values
   (a guard against a bad step).

About 35 renders of a 512 px picture is about 0.1-0.2 s on the GPU. The decode
(about 0.7 s for a raw, measured in #84) dominates, so roughly 1 s a photo. 200
photos is about 3-4 minutes as a background task. **Measure before promising
that**, on JW's machine.

Applying to many photos is **one undo step**, as today. Each photo is solved on its
own, and a stack can opt into one pooled solve (below).

## The controls

**Save** (Develop › Utilities › Save as preset…, #681): a name and the group ticks,
as today. Each tickable group says how it travels, "matches the look" or "copies
the values", from the table above. No per-group choice in version 1; one can come
later if JW wants the old copy-the-numbers behaviour for a group.

**Apply** (Develop › Utilities › Apply preset…, the palette `/preset`, Claude's
`develop_preset_run`):

- **Strength**, 0-100%, default 100%. It blends each solved slider between the
  photo's neutral and the solved value. For "a bit of this look".
- **Per photo**, or **one set for the stack**. One set solves on the stack's pooled
  measurements and gives every frame the same values, so a burst doesn't flicker.
  This mirrors #71's per-stack Auto; the default is per photo.
- The result line: "Applied to 24 photos; 3 couldn't fully match (a night shot)",
  with those photos selectable.

**Claude:** `develop_preset_run` returns per photo the solved values, the residual
and whether it matched; `dry_run` (#646) returns the same without writing.
`develop_preset_set` saves the targets. "Match this photo's look to that photo",
the album agent's Match Total Exposures and Match Colour, is the same call with a
photo instead of a saved preset: `develop_look_match {from, to}`. Its name goes to
naming.md when built.

**Settings › Develop › Presets** (#674) lists them; a row shows which groups match
and which copy.

## What a preset stores

`{ name, groups, version, looks: { neutral, developed } (each: colour: {cast_a,
cast_b, chroma_mean, chroma_p90}, light: {lstar_p: [9], clip_white,
face_lstar?}), absolute: { key: value }, source: { path, settings } }`

The source's neutral look is kept so applying can derive relative targets and
judge whether a photo is in the same light (see the 2026-10-04 ruling below).

- `version` is the measure's version. A preset saved under an older measure is
  re-measured from its `source` photo and settings when that photo is still in the
  catalog; otherwise it applies with its stored targets and says so.
- `source.settings` keeps the old copy-the-values behaviour possible and shows
  what the look was made from.
- Pre-release: no migration. JW has no presets saved.

## How we know it works (the measure)

From a stack JW has edited himself (the edited Witchy chapters, and the Lightroom
batches in `lr-export`):

- Save a preset from one of his edited frames. Apply it to his other edited frames
  in the same scene, starting from neutral.
- Compare each result to **his own edit** of that frame (ΔE76 on the 512 px
  render), against today's copy-the-numbers preset.
- **Pass:** the median ΔE is lower than copy-the-numbers on most scenes, and lower
  by a clear margin on the scenes where the light changed (shade to sun, sunset).
  Report it per photo.
- Then JW judges a side-by-side page (source, copy-the-numbers, match-the-look)
  on a few scenes he picks, as for #71. His pick decides.

## What the measure found (step 4, Dev-2, 2026-10-04) and the ruling

Measured on JW's own 15 Camille edits (his Lightroom exports and his XMP
sliders): 30 pairs, the source being the 2 nearest-in-time photos, ΔE76 at
256 px to his export of the target. Median ΔE to his edit:

| | all 30 | same light (n=15) | light changed (n=15) |
|---|---|---|---|
| neutral | 19.6 | | |
| copy the numbers | 14.4 | 14.1 | 19.3 |
| match, absolute targets (as designed above) | 19.7 | 7.8 | 23.2 |
| match, **relative** targets | | 6.5 | 22.3 |
| ceiling (match against the photo's own look) | 5.3 | | |

"Same light" here is |ΔL* median| < 8. On the 3 near-duplicates, matching
reached 4.4-5.2 (the ceiling) against copy's 13-15.

What it means:

- **Inside one light, matching wins by a lot**, and relative targets beat
  absolute ones. A relative target is the target photo's own neutral look plus
  the source edit's change (the source's developed look minus its neutral look).
- **Where the light changed, nothing beat copying the numbers.** JW sets exposure
  per frame. An absolute target pulls a frame toward the source's picture, which
  isn't what he does. Matching colour only and copying tone didn't help either
  (22.6). The pass criterion ("clearly lower where the light changed") failed,
  so the design changes.

**Ruling (Tech Lead):**

1. A preset stores **both looks of its source**, the neutral one and the
   developed one, as well as the source's slider values. The relative offsets and
   the absolute targets both follow from those.
2. **Applying chooses per photo.** When the target's neutral look is in the
   source's light, it solves to the relative targets (target neutral + offset).
   Otherwise it copies the numbers.
   - "In the source's light" is decided only from what exists at apply time:
     the two photos' **neutral** renders (ΔL* median, and the cast difference
     if that separates better). Never from JW's edit.
3. **The result line says which way each photo went**, e.g. "Matched 18, copied
   the values on 6 (different light)". The MCP result has a per-photo `how`.
   `dry_run` shows the same without writing.
4. **Strength** scales whichever happened: the solved sliders, or the copied
   values measured from neutral.
5. Stack use is the main case. "One set for the stack" stays.
6. **`develop_look_match {from, to}` keeps absolute targets.** Its job is to look
   like another picture (the album agent's Match Exposure and Colour), not to
   predict JW's per-frame choice. It's built on the same solver, and it isn't the
   preset default.

**Before JW's page:**

- Pick the gate's threshold on the Camille pairs.
- Then test the gate **unchanged** on a second set JW edited (the Witchy chapters
  or an `lr-export` batch). The threshold was chosen on these same 30 pairs, so
  this second set is the honest test.
- Pass: on both sets, the per-photo choice (the hybrid) has a median ΔE no higher
  than copy's overall, and a clearly lower one on same-light pairs.
- Then the side-by-side page goes to JW: source, copy, and the hybrid. His pick
  decides.

**The held-out result (Dev-2, 2026-10-04, wt/lens 03c152e, example look_scenes).**
The Witchy edits weren't usable: 265 of 316 are one identical bulk edit. The
second set is JW's 11 Pisgah frames (22 pairs; one tone preset on all of them,
white balance as shot).

- **A gate on the lightness gap fails.** On Pisgah it's worse than copy at
  every threshold above 6.
- **A gate on the cast gap passes.** This is the hypot of the a*, b* gap between
  the two neutral renders: relative match under 1.0, otherwise copy. The
  threshold was chosen on a plateau of 0.5-1.0 on Camille.

| Median ΔE to his edit, hybrid vs copy | Camille | Pisgah (threshold unchanged) |
|---|---|---|
| all pairs | 9.2 vs 14.4 | 11.2 vs 11.2 |
| same light | 5.4 vs 14.1 | 9.7 vs 9.9 |
| light changed | 19.3 vs 19.3 | 11.6 vs 11.6 |
| pairs that went relative | 6 of 30 | 3 of 22 |

Pisgah shows the hybrid does no harm. With one preset on every frame, copy is
already exact there, so there is nothing to beat. The medians are taken over the
pairs where his export aligns with the render, which may be fewer than all the
pairs; the cell counts are asked for.

**Ruling:** the gate is the cast gap of the two neutral renders, threshold
1.0. Build step 3 with it. The page goes to JW now (source, copy, hybrid with
its `how`, and his own edit; 5 scenes); his pick decides.

The real held-out test would be a set where JW edits each frame by hand in
changing light. Run it when such a set exists.

Caveats carried forward:

- 15 photos is a small set.
- Copy leaves white balance as shot, because Lightroom's Kelvin isn't in the
  numbers.
- Nearest-in-time isn't always the same scene, which is one more reason the gate
  must look at the pictures.

## Build order

1. `look::measure`: a pure function from an sRGB8 picture to the targets, with
   tests on synthetic pictures (a grey card at known L*, a known cast, a known
   chroma).
2. `look::solve`: on the engine, with `export_fit_rgb8(512)`. Tests: a photo
   solved against its own developed targets lands within a small ΔE and near its
   own slider values; a photo with a +0.5 EV offset gets about −0.5 EV back.
3. The preset store change and `develop_preset_run` on the solver, one undo step;
   the stack option; the result line; MCP fields and `dry_run`.
4. The measure above on JW's edits, and the side-by-side page for JW.
5. Auto (#71) step 2 swaps its fixed recipe for `look::solve` with fitted targets.

Steps 1-2 are one dev's work in hours, not days. Step 4 needs JW's eyes.

## Open (none blocks step 1)

- The name: JW's to choose ("preset" until then).
- Should Strength also scale the absolute groups? Version 1: no, Strength scales
  only the solved sliders.
