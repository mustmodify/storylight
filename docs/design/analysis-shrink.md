# One shared downscale for the analysis measures (#369)

**Status:** done 2026-09-26 (Dev-1). `ANALYSIS_VERSION` 1 -> 2: every stored analysis record is measured again.

## What changed

A frame's first measure decoded the camera's 45 MP preview once and then made two separate Triangle resizes from the full
frame: the luma to 1000 x 1000 for sharpness (about 680 ms on a portrait R5, dev profile) and the RGB to 512 x 512 for blown
area (about 780 ms), out of about 2.1 s for the whole measure. Now the preview is averaged down once by a whole number
(`analysis_small`, `subjects::box_down`, to about 2048 px on the long side: 8192 -> 2048, about 160 ms), and both are made from
that (about 100 and 50 ms). The two measures together went from 1.9 s to 0.4 s a frame (three threads at once, dev profile,
over 588 frames), about 1.5 s saved on every first analysis of every frame.

The values moved, because a box average takes a little more fine detail out before the 1000 px grid than the full-size
Triangle does. The thresholds were fitted on the old numbers, so what was done about each:

- **Sharpness (variance of the Laplacian, `best_region`):** read about 10% lower (new/old median 0.88 on Witchy, 0.91 on
  Pisgah; 0.92 over the softest quarter of frames, 0.87 over the sharpest). Multiplied by `SHRINK_GAIN` = 1.11, the ratio of
  the two medians, so the thresholds (140 / 250 / 420 / 700, and the ramp 90 .. 800) keep their meaning. A gain cannot change
  the order of frames.
- **Blown area:** not touched. The blown fraction barely moves (mean 0.0131 -> 0.0129 on Witchy, 0.0015 -> 0.0015 on Pisgah;
  the largest change of any frame 0.0006 and 0.0020), and the count of frames that earn a blown issue changes by one.

`assess_sharpness` (the public per-path reading) goes through the same shared downscale, so it equals what the analysis stores.
Subjects keep their own `box_down` to 1280 px (they could take the shared one; not done).

## Before and after, whole shoots

`crates/library/examples/shrink_refit_probe.rs`: every raw of a shoot, decoded once, both ways measured, all frames. Dev
profile. "After" is the production reading (the gain included).

| | Witchy Vibe Test Shoot 1 (239 frames) | Pisgah Walk, Oct 11, 2026 (349 frames) |
|---|---|---|
| sharpness grades 0..4, before | [1, 0, 0, 3, 235] | [32, 32, 65, 136, 84] |
| sharpness grades 0..4, after | [1, 0, 0, 2, 236] | [32, 29, 67, 137, 84] |
| frames that change grade | 1 (0.4%) | 6 (1.7%) |
| ...without the gain | 4 (1.7%), all down | 65 (18.3%), all down |
| `best_region` after / before: p10, median, p90 | 0.95, 0.98, 1.01 | 0.98, 1.01, 1.04 |
| blown-area issues, before / after | 90 / 89 (1 frame flips) | 12 / 12 (none flip) |
| rank correlation of `best_region` over the shoot | 0.9982 | 0.9992 |
| runs of 10 consecutive frames with the same sharpest frame | 22 of 24 | 34 of 35 |
| the measures per frame, before / after | 1897 / 404 ms | 1882 / 394 ms |

The runs where the sharpest frame changed moved to the neighbouring frame, two near-ties each (Witchy `_T1A8765` -> `_T1A8764`,
`_T1A8806` -> `_T1A8807`; Pisgah `_T1A0888` -> `_T1A0891`).

A burst, the monarch frames `_T1A1070` .. `_T1A1079` (Pisgah), by `best_region`:

| frame | before | after | rank before | rank after |
|---|---|---|---|---|
| _T1A1070 | 466 | 468 | 2 | 2 |
| _T1A1071 | 739 | 760 | 1 | 1 |
| _T1A1072 | 378 | 388 | 3 | 3 |
| _T1A1073 | 266 | 271 | 9 | 9 |
| _T1A1074 | 259 | 267 | 10 | 10 |
| _T1A1075 | 283 | 289 | 8 | 8 |
| _T1A1076 | 375 | 370 | 4 | 4 |
| _T1A1077 | 347 | 348 | 6 | 5 |
| _T1A1078 | 292 | 308 | 7 | 7 |
| _T1A1079 | 349 | 347 | 5 | 6 |

Eight of ten keep their rank; two near-ties (347 / 349) swap.

## Not done

- Subjects (`subjects::measure`) still shrinks the full frame itself (about 86 ms); it could take `analysis_small` too.
- Frames already measured are re-measured on the next pass (the bump), the subjects too when the detectors are installed.
