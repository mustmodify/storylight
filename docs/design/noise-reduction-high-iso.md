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
3. **Colour.** The chroma tolerance is scaled by the noise of the colour ratio (five spreads over brightness, never under 0.5),
   and the brightness tolerance of the colour average never reads under an ordinary frame's 0.01. A photo with far more noise in
   its darkest bands than an ordinary frame (`chroma_gate`: 0 for 8902, 4849-2 and 7747, about 0.8 for 7296) also accepts a
   five times wider range of colours as "the same surface". Colour speckle at Color 25 (flat areas, encoded):

   | | Lightroom | before | after |
   |---|---|---|---|
   | 8902 (ISO 800) | .0032 | .0032 | .0031 |
   | 4849-2 | .0044 | .0047 | .0047 |
   | 7747 | .0024 | .0035 | .0031 |
   | 7296 (ISO 10000, shadows) | .0027 | .0330 | .0101 at Luminance 0, .0081 with Luminance 30 to 100 |

   7296 is within 3 x Lightroom's, not the 30 % the design aimed at; the best any setting gave was .0067 (Color 75, tolerance x10).
   What was tried on 7296: the tolerance alone .0330 -> .0182; wider rings (9 and 17 photosites, 100 taps) .0182 -> .0189, no help
   and no measurable cost, so they were taken out; the gated tolerance (x4) .0083, (x10) .0078. The remaining speckle is probably
   structure Lightroom smooths away rather than noise a wider average removes.

Cost of the noise-reduction pass (`denoise_pass_timing`, RTX 2060, per rebuild): 24 MP window 129 / 169 / 150 ms for Color 25 /
Luminance 100 + Color 25 / both 100; 11.6 MP working image (a fit-view slider drag) 34 / 35 / 36 ms. These are as before the
change: the table lookup and the gate add nothing measurable.
