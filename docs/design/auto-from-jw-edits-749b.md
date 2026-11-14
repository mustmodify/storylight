# Auto from JW's own Lightroom edits (#749 stage B): research and design

**Status:** research note, 2026-11-08 (Dev-3). Counts only; the catalogs were opened read-only (`mode=ro&immutable=1`) and never written. Nothing is built, nothing is in the app.

## 1. What stage A taught (the bar for stage B)

Predicting Lightroom's Auto numbers per photo (299 photos, held out one collection at a time): a ridge on histogram and zone statistics beats the median on slider error for nine of ten sliders, yet in the picture (mean pixel dE against Lightroom's Auto export) the regressors did not beat today's recipe (15.75 against 14.76). Temp and Tint hurt most (+0.90 and +0.37 dE: they move every photo, today's gated pull moves few). Only Exposure helped alone (-0.31). Exposure + Highlights + Whites together gained 0.33 dE and won on 52 % of photos, under the 0.4 dE and 55 % bar. So: **judge by the render, not by the slider error**, and keep the gate for Temp/Tint.

Also: stage A's target (Lightroom's export) carried Auto white balance and lens correction that we do not render, which blurred the dE. A target made from JW's own sliders, rendered by our own pipeline, removes that.

## 2. The training set in JW's catalogs (counts)

Catalog `lightroom-catalog-starting-august-2023-v13-5.lrcat`: 78,233 images (47,951 RAW, 2,630 DNG, 25,383 JPG, 2,044 video). Older: the 2023 catalog 52,297 images, the 2022 catalog 15,772 (their history was not examined).

| Slice (RAW and DNG) | Photos |
|---|---|
| with 2 or more history steps | 17,360 |
| with 4 or more history steps | 5,416 |
| with a hand-made Exposure, Contrast, Highlights, Shadows, Whites, Blacks, Vibrance, Saturation, Temperature or Tint step | **2,028**, in 203 folders |
| of those, with an "Auto Settings" step too (Auto, then JW's correction) | 1,125 |
| picked or rated 1 star or more | 2,226 |

The most common steps are Auto Settings (15,220), Auto White Balance (9,862), Crop (7,453); then the hand sliders (Exposure 2,127, Shadows 1,690, Contrast 1,606).

**What this means.** About 39,000 photos carry non-zero tone sliders, but their medians are Adobe's Auto (Contrast +10, Highlights -10, Shadows +15, Whites -10, Blacks -20, Vibrance +10): that is Lightroom's taste, not JW's. JW's taste is in the 2,028 with hand steps. It is a small set, picked by him (he edits the photos he likes), so a model trained on it learns "how JW finishes a photo he cares about", which may not suit the other 45,000. That is a caveat to tell him, not a reason to skip it.

## 3. Literature (short)

- **MIT-Adobe FiveK** (Bychkovsky, Paris, Chan, Durand, CVPR 2011): 5,000 raws, each retouched by five experts; the standard set. Later work trains on one expert's pictures (usually C). Its input photos are a narrow slice of cameras, so models generalise poorly.
- **Distort-and-Recover** (Park et al., CVPR 2018): enhancement as a sequence of global adjustments learned by reinforcement learning from pairs, compared with Lightroom's auto.
- **Multimodal prediction and personalization of photo edits** (arXiv 1704.04997): 345,000 images with Lightroom slider values from 3,200 users, 11 basic sliders. It finds a plain MLP collapses to the average edit and uses a generative model to keep the modes: the same shape of problem as our Highlights and Shadows, whose spread (about 10 units) is as large as the error left after regression.
- **PerTouch** (AAAI 2026) and **InstantRetouch** (arXiv 2602.17044): personalise from a user's edit history or a few examples. Both are image-to-image models: heavy, and not slider-shaped. Our per-slider ridge is the same idea at the size we can ship.

None regresses sliders from a single user's catalogue with a render-based judge; that is the new part here. (One search per topic; full texts not read.)

## 4. Design

1. **Extract** (read-only copy of the catalog, then SQLite): for each of the 2,028 photos, the stem and path, JW's **final** sliders (the settings text), and, where present, the first "Auto Settings" step's sliders. Output: one TSV of numbers; no pixels, no photos kept.
2. **Targets, two ways.** (a) JW's final sliders. (b) His change from Lightroom's Auto on the 1,125 that have both: if his corrections are consistent (always lift shadows, always cool the whites) that is a smaller thing to learn than the whole recipe.
3. **Features:** the stage-A ones (neutral-render histogram, headroom, zone statistics), computed by our own pipeline from the raw. No CLIP: stage A showed it adds nothing.
4. **Model:** per slider a ridge, falling back to the median, held out one **collection** (folder) at a time over the 203 folders; Temp/Tint left to the gate unless the render says otherwise.
5. **Judge:** mean pixel dE between our render with the predicted sliders and our render with **JW's final sliders** (both by us, so no white-balance or lens mismatch), against today's Auto as the baseline and as shot as the floor. Bar as for stage A: at least 0.4 dE better than today's Auto and winning on 55 % of photos, then JW's side-by-side page (as shot, ours, his own edit), where his eye decides.
6. **Cost:** CPU for the extract and the fit; GPU for the render judge, in chunks under the 20 minute lease cap (about 10 photos a minute, so 2,028 photos is about 3 hours: use a sample of 400 across the collections first).

## 5. Open points, not JW's questions

- Do the raws of the 2,028 still exist on E:, after the M: dedup? Check before anything else (paths come from the catalog's folder table).
- Whether the "Auto Settings" step text holds the Auto numbers (the table has a `text` column per step): to be read in step 1.
- Selection bias (above) and the small set: say so with the result.
- Settings that our pipeline does not render (masks: 580 photos; Dehaze, Clarity, Texture on a few hundred): leave those photos out of the dE judge.

## 6. Recommendation

Do steps 1 and 2 (CPU, an hour of work) and report the real counts and whether his corrections of Auto are consistent. That alone says whether stage B can beat stage A; only then spend GPU on the render judge.

## 7. Result of steps 1 to 3 (2026-11-08, CPU only; the data stays in `E:\research\749\stageB`, not in git)

**Step 1 and 2, the extract.** All 2,028 raws with JW's hand edits exist at their catalog path (209 folders; 463 have local masks). 1,125 of them (139 folders) also have the Auto step, so his correction of Auto is measurable (Auto = the value before his first touch of that slider). He touches Exposure on 552 of them, Contrast 442, Highlights 464, Shadows 525, Whites 517, Blacks 478, Saturation 251, Vibrance 188, Temp 414, Tint 164. His corrections go both ways on every slider (for example Highlights 148 up, 316 down; Whites 201 up, 316 down), typically 17 to 26 units when he touches a tone slider. Inside a folder with five or more edits they go the same way on 75 to 82 % of photos.

**Step 3, four predictors of his correction** (mean absolute error, ratio to zero, averaged over the ten sliders, each on the photos it covers; the global median is 0 on every slider, so "zero" and "global median" are one predictor):

| Predictor | Error vs zero | Covers |
|---|---|---|
| (c) the shoot's median, leave-one-out | -12 % | 1,090 of 1,125 (97 %); nearer than zero on 45 % |
| (d) the first 1 edit he made in the folder | +36 % | 986 (88 %) |
| (d) the first 2 edits | +22 % | 882 (78 %) |
| (d) the first 3 edits | -1 % | 803 (71 %); nearer than zero on 41 % |

At k = 3 Contrast (-18 %), Shadows (-13 %), Highlights (-12 %) and Exposure (-11 %) improve and Tint (+73 %) worsens. **His first edits in a shoot do not predict the rest better than doing nothing.** Only the whole shoot's median helps, and it needs the shoot already finished, so it is not available while he edits.

**Outcome.** No GPU render judge was run. #749 stops at today's Auto (the Tech Lead's ruling 3115). The caveat: with most corrections at 0 on any one slider, zero is a hard baseline for absolute error; a render-dE judge could read differently, but nothing here suggests it would flip.
