# Noise reduction on high-ISO frames (#78, phase 1)

Status: built (Luminance and the fit-view share); colour on very noisy frames partly done. 2026-10-11, Dev-1.

## What was measured

JW's batch D (Lightroom exports, settings read from each export's XMP) against our render of the same raw at its defaults, on
the middle 1200 x 1200 photosites, with `lightroom_detail_comparison` (ignored test; `STORYLIGHT_LR_MASK` makes every export
of a scene use the flat and textured pixels of that scene's Luminance 0 export, and the run prints that the window was found in
the same place for both). Grain is the spread of luma around its 3 x 3 average in flat areas, crispness the |Laplacian| in
textured areas, colour speckle the spread of (r-g, b-g) in flat areas. All in the encoded picture.

| scene (ISO) | | Luminance 0 | 30 | 60 | 90 (80 for 7747) |
|---|---|---|---|---|---|
| _T1A7296, sunrise in shadow (10000) | Lightroom grain / crispness | .0427 / .137 | .0217 / .072 | .0130 / .047 | .0041 / .022 |
| | ours at its 100 | .0593 / .178 at 0 | | | .0245 / .079 |
| _T1A7747, stage (12800) | Lightroom grain | .0100 | .0082 | .0078 | .0074 |
| | ours at 0 / 100 | .0111 | | | .0090 |
| _T1A4849-2, birds (10000) | Lightroom grain | .0095 | .0076 | .0071 | |
| | ours at 0 / 30 / 60 / 100 | .0133 | .0105 | .0092 | .0083 |

- 7747 and 4849-2: ours does what Lightroom does. Nothing to fix in Luminance there.
- 7296: Lightroom's Luminance 30 and 60 leave 51 % and 30 % of the grain; ours at its maximum leaves 41 %. Colour speckle:
  Lightroom 0.0027 (0.0019 at 90), ours 0.033 to 0.038 at every Luminance setting (the other scenes sit at 0.0035 to 0.0047, and
  there ours matches).

## What the experiment says

Scaling the luminance tolerance `GRAIN` (0.03, "full strength to ISO 3200") on 7296:

| ours | grain / crispness |
|---|---|
| GRAIN x 4, Luminance 30 | .0199 / .066 (Lightroom 30: .0217 / .072) |
| GRAIN x 4, Luminance 40 | .0140 / .050 (Lightroom 60: .0130 / .047) |
| GRAIN x 8, Luminance 60 | .0058 / .023 (Lightroom 90: .0041 / .022) |

So on this frame the noise is about four times what the fixed tolerance assumes. The bilateral weights read the noise as edges
and do nothing; once the tolerance is large enough the same filter reaches Lightroom's grain AND crispness together at 30 and
60. Lightroom's slider is also convex: 30 behaves like 1.2 x our tolerance there, 60 like 1.7 x, 90 like 5 x or more.

The colour speckle does not move at all with `GRAIN` (0.0334 to 0.0382 at every scale). `colour_average` compares chroma
(rgb over brightness plus the 0.002 floor) with a fixed tolerance of 0.5; in deep shadows the noise of that ratio is far
more than 0.5, so no neighbour counts and the average is the pixel itself.

## Proposal

1. **Measure the image's noise, per brightness band.** From the demosaiced window, the robust spread (median absolute
   deviation) of the high-pass of sqrt-brightness over flat 8 x 8 blocks, in about eight brightness bands: a small table, one
   per window build (CPU, a few ms at 2400 x 2400). The shader takes the band's value instead of the constant `GRAIN`.
   Shadows, where read noise dominates, then get the larger tolerance they need; ordinary frames get about 1 x, as today
   (7747 and 4849-2 stay as they are).
2. **Slider to tolerance.** Luminance 0..100 maps to a multiple of the measured noise, convex, fitted so that the ratios to
   each scene's own Luminance 0 match Lightroom's (targets above). The ISO 800 calibration (`_T1A8902`) must still hold.
3. **Colour.** The chroma tolerance becomes the noise of the ratio (measured noise over brightness plus floor), not 0.5; the
   wider rings come in earlier when that noise is large. Target: colour speckle within 30 % of Lightroom's on 7296 at
   Color 25, and unchanged on 4849-2, 7747, 8902.
4. **Tests, fail first.** A synthetic frame with grain four times the old tolerance in its shadows and a hard edge: today's
   filter leaves the grain (and the speckle), the new one removes it and keeps the edge. The estimator on known synthetic
   noise (flat, edges, a gradient). Calibration targets per scene as an ignored test next to `lightroom_detail_comparison`.
5. **Then JW's eye**: a 3-up page (as shot | ours | Lightroom) for 7296 and 7747 at Luminance 30 and 60.

Estimate: a few hours of builder work plus lease time for the calibration runs. Not for the 14:00 build.

## Not part of this, but seen

Our crispness at Luminance 0 is above Lightroom's on two of three scenes (7296: .178 vs .137; 7747: .189 vs .114;
4849-2: .074 vs .064). `SHARPEN_GAIN` was fitted on one ISO 800 frame; it is worth a separate look (#76 and the Sharpening
items in #78).

## What was built (Tech Lead's three conditions, board 1015)

1. **One noise table per photo.** `noise.rs`: `measure_strips` reads the spread of sqrt-brightness in 16 x 16 blocks, eight
   brightness bands, from sixteen strips of the working image read back once at load (before any Develop slider), and keeps the
   quiet end of each band's blocks (an edge or texture has more spread than noise alone). Per photosite: a view whose texels
   average `site` x `site` photosites divides by `site` (`NoiseTable::at_site`; the shader does it). A band reads between 0.002
   (a clean frame) and 0.05 (a patch that is texture, not noise; _T1A7747's stage lights read 0.10 to 0.17 before the cap).
   The table lives on the photo's image plane and feeds the working image's pass, the 100 % window's and the export's (which
   renders through the window). Test: `fit_view_and_the_window_leave_the_same_share_of_grain`: before, 0.47 of the grain left
   in fit view against 0.29 in the window (the old 0.44 vs 0.19 note); the fix is that the filter's spatial taps are weighted
   in texels, not photosite distance, so a fit-view texel (which already averages 2 x 2) gets the same share. Now 0.286 and 0.286.
2. **One Luminance curve.** The tolerance for "the same surface" is `multiple(L) x spread(brightness) / site`, with the multiple
   fitted once on all four scenes: 0 -> 0, 30 -> 1.8, 60 -> 3.0, 90 -> 5.0, 100 -> 6.0 (lines between). The old fixed tolerance
   was 3 x 0.01 x L. Error per scene, grain left as a share of that scene's own Luminance 0, ours minus Lightroom, in points:

   | Luminance | 7296 (ISO 10000) | 4849-2 (ISO 10000) | 7747 (ISO 12800) | 8902 (ISO 800) |
   |---|---|---|---|---|
   | 30 | -9 | +3 | 0 | -7 |
   | 60 | -8 | +4 | +7 | |
   | 90 | +4 | | | |

   7747 stops improving above 60 (its lights are texture; ours cannot get below about 90 % there). Crispness: Lightroom's
   Luminance also softens detail more than ours on 8902 and 4849-2; ours falls with it only on 7296.
3. **Colour.** The chroma tolerance is scaled by the noise of the colour ratio (five spreads over brightness, never under 0.5),
   and the brightness tolerance of the colour average never reads under an ordinary frame's 0.01, so clean frames stay as
   calibrated. Colour speckle at Color 25 (flat areas, encoded): 

   | | Lightroom | before | after |
   |---|---|---|---|
   | 8902 (ISO 800) | .0032 | .0032 | .0031 |
   | 4849-2 | .0044 | .0047 | .0047 |
   | 7747 | .0024 | .0035 | .0035 |
   | 7296 (ISO 10000, shadows) | .0027 | .0330 | .0182 |

   7296 is not solved: ours is flat at .018 from Color 25 to 100. The colour average is 5 x 5 taps (plus rings at 3 and 5
   photosites), which can reduce white colour noise by about 5 x; from .0606 at Color 0 that is the .018. Lightroom reaches
   .0027, which takes a chroma average over hundreds of photosites on this frame. Next step if wanted: a wider ring set when the
   measured noise is high (GPU cost: about 125 taps a pixel on a noisy frame only).
