# The Develop sliders, measured (#489, 2026-11-08)

Dev-1, main c972dcc0, the `slider_table` example of `storylight-pipeline`. Each slider is drawn at 256 px (the fit view: the working image shown
several times smaller, which is how a person judges a slider) at -100, -50, +50 and +100 against the same raw with every slider at 0. Three R5 raws,
read only: `Sunrise-Alderbrook T1A4459` (bright sky, neutral spread 191), `Biltmore-at-Night T1A7730` (dark interior, spread 23, mean L* 3),
`Camille-1 T1A2387` (portrait, spread 127). Per cell: change in the display luma's p95-p5 spread (levels of 255) / mean change of L* / mean per-pixel
dE76 against the neutral picture, averaged over the three raws. A dE under about 1 is not visible. There is no per-slider Lightroom export at the same
value in `_pictures\lr-export` (only whole-edit exports and the earlier calibrations #543, #799, #823), so there is no dE-to-Lightroom column.

```
Exposure (EV: +-5, +-2.5)    -5: -103.1 / -25.01 / 25.69   -2.5: -71.5 / -18.75 / 19.20   +2.5: +35.9 / +25.65 / 26.50   +5: +0.5 / +45.43 / 46.97
Contrast                     -100: -22.8 / +3.37 / 6.14   -50: -10.6 / +1.68 / 2.79   +50: +8.7 / -1.13 / 2.42   +100: +14.8 / -1.04 / 3.78
Highlights                   -100: -13.6 / -1.45 / 1.94   -50: -3.9 / -0.52 / 0.66   +50: +4.3 / +0.56 / 0.69   +100: +10.0 / +1.66 / 1.84
Shadows                      -100: +0.2 / -2.67 / 2.89   -50: +0.4 / -1.94 / 2.11   +50: -3.3 / +2.58 / 2.71   +100: -9.8 / +5.49 / 5.65
Whites                       -100: -11.4 / -1.47 / 1.93   -50: -6.7 / -1.17 / 1.34   +50: +8.6 / +1.58 / 1.77   +100: +24.2 / +6.35 / 6.63
Blacks                       -100: -11.5 / -8.93 / 9.90   -50: +0.2 / -3.62 / 3.93   +50: -3.7 / +3.88 / 4.02   +100: -5.9 / +8.28 / 8.47
Temp                         -100: -2.1 / -0.83 / 8.21   -50: -0.9 / -0.41 / 4.21   +50: +0.4 / +0.40 / 4.42   +100: +0.3 / +0.80 / 9.09
Tint                         -100: +8.0 / +2.70 / 8.90   -50: +4.3 / +1.39 / 4.64   +50: -4.8 / -1.49 / 5.04   +100: -10.2 / -3.06 / 10.46
Vibrance                     -100: +11.2 / +2.64 / 5.11   -50: +6.3 / +1.46 / 2.89   +50: -3.5 / -0.81 / 1.69   +100: -14.2 / -3.29 / 7.01
Saturation                   -100: +13.0 / +3.02 / 5.83   -50: +6.2 / +1.44 / 2.87   +50: -6.5 / -1.56 / 3.34   +100: -16.3 / -3.76 / 8.16
Texture (also +500)          -100: -0.7 / +0.07 / 0.45   -50: -0.1 / +0.03 / 0.27   +50: -0.0 / -0.02 / 0.24   +100: +0.1 / -0.04 / 0.40   +500: +1.1 / -0.02 / 1.84
Clarity                      -100: -2.6 / -0.01 / 1.25   -50: -1.5 / -0.01 / 0.68   +50: +1.9 / +0.02 / 0.67   +100: +4.3 / +0.05 / 1.21
Dehaze                       -100: -55.7 / +30.93 / 31.44   -50: -35.5 / +19.00 / 19.34   +50: -12.6 / -5.98 / 6.35   +100: -32.3 / -12.90 / 13.90
Encrisp                      -100: -64.9 / +28.87 / 29.49   -50: -42.2 / +17.78 / 18.14   +50: -8.7 / -3.90 / 4.07   +100: -19.3 / -8.58 / 8.86
Curve Highlights             -100: +0.0 / -0.00 / 0.00   -50: +0.0 / -0.00 / 0.00   +50: +0.0 / +0.00 / 0.00   +100: +0.0 / +0.00 / 0.00
Curve Lights                 -100: +0.0 / -0.01 / 0.01   -50: +0.0 / -0.00 / 0.01   +50: +0.0 / +0.00 / 0.01   +100: +0.0 / +0.01 / 0.01
Curve Darks                  -100: -17.2 / -1.91 / 2.00   -50: -8.4 / -0.94 / 1.02   +50: +7.4 / +0.90 / 0.99   +100: +13.5 / +1.76 / 1.90
Curve Shadows                -100: -11.0 / -6.21 / 6.42   -50: -5.4 / -3.28 / 3.42   +50: +5.7 / +3.60 / 3.75   +100: +10.7 / +7.41 / 7.61
Vignette amount              -100: -0.5 / -8.29 / 8.50   -50: -1.6 / -3.52 / 3.65   +50: +2.7 / +2.83 / 2.96   +100: +8.4 / +5.11 / 5.26
Sharpen amount (75, 150)     +75: -0.0 / -0.01 / 0.07   +150: -0.0 / -0.01 / 0.11
Noise luminance              +50: -0.0 / -0.01 / 0.04   +100: -0.1 / -0.01 / 0.05
Noise colour                 +50: -0.0 / -0.01 / 0.06   +100: -0.0 / -0.01 / 0.06
```

## Reading it

- **DEAD: Curve Highlights and Curve Lights.** dE 0.00 to 0.02 at -100 and +100 on all three raws (the spread does not move at all). Everything else
  moves. The audit's item 4 second half ("barely move a raw") is now "do nothing": the parametric curve runs before the raw's base tone and the two
  rows' bands land where the base tone has already squeezed the values. Curve Darks and Curve Shadows work (dE 1.9 and 7.6 at +100).
- **WEAK at fit view: Texture.** dE 0.2 to 0.7 at +-100 (not visible), 1.1 to 2.8 at +500, per raw. #799 and #823 matched Lightroom's Texture at a matching
  width on full-size exports, so this may be Lightroom's own behaviour at fit view; to judge against Lightroom at fit view.
- **WEAK: Clarity.** dE 0.4 (dark), 1.2 (sky), 2.0 (portrait) at +-100; the spread moves +-3 to +-13.
- **WEAK: Highlights.** +100 is dE 1.8 (-100 is 1.9): Lightroom's measured effect for a raw, so by design; Whites +100 (6.6) and Shadows +100 (5.7) work.
- **Dehaze + LOWERS the spread** (-12 on the dark frame, -30 on the sky, -55 on the portrait at +100, with L* down 1, 14 and 24): it deepens and flattens
  rather than adding contrast. This is variant B, JW's choice in #364; named here because the name promises the opposite. Dehaze - is very strong (L* up
  20 to 44, the spread down 13 to 89). Encrisp moves the same way, a little less.
- **Contrast + on the dark frame lowers its spread** (23 to 9: the darks are crushed); on the sky and the portrait +100 is +30 spread and -100 is -35 to -39.
- **About zero at fit view, by design:** Sharpen amount (dE 0.07 and 0.11 at 75 and 150), Noise luminance (0.04, 0.05) and Noise colour (0.06). Judge them zoomed in.
- **Work, moderate to strong:** Exposure, Contrast, Whites, Shadows, Blacks, Temp, Tint, Vibrance, Saturation, Curve Darks, Curve Shadows, Vignette.
