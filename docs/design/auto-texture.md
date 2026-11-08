# Auto Texture (#749): the plan to put it in the app

Status: **plan, nothing built** (Dev-2, 2026-11-07, for the Tech Lead; rulings 2789, 2796, 2798). The research is in `E:\research\749` (not in git):
`cues\cues.py`, `proto.py`, `nmodel.py`, `nscore.py`, `gain.py`, the pages JW labelled, and `second_path.txt`. It is a look change, so it lands
only after JW's by-eye pass on the same 20 frames rendered **by the app**, not by the prototype.

## 1. What it does, in JW's words

Texture (the slider, 0..+500, TEXTURE_MAX; +200 until #799) helps a frame where there is a sharp, fine-detail subject (fur, feathers, rock, grass) and hurts where it
would amplify noise, sit on a soft or blurry area, or sharpen something he does not want sharpened (a building, a smooth gradient). Auto Texture
sets an **amount per place**, not one number per photo, and leaves the global Texture slider alone. His labels (20 frames have an answer):
yes on Biltmore 8425/8465/8265/8266, Pisgah 1038, the Bird, Bridal Veil rock 7966/8038, the Church **grass** (not the building), Fall Foliage 1222;
no on DuPond 8815 and Woods 5350 ("don't amplify noise"), Fall Foliage 1250 ("too blurry to care"), Pisgah 1188 (foliage, leave alone).

## 2. The rule (as measured; ruled 2789, 2796, 2798)

amount(x) = where(x) x region(x) x noise_veto(x) x halo_cap(x), in Texture points (0..150, the fit view's FIT_MAX; Texture's own top is 200).

| piece | what | measured in |
|---|---|---|
| where | the in-focus plane: sharp cells (Tenengrad fine-scale share over 24 px cells), the weighted-median depth d* of the sharp cells, a Gaussian match of the depth to d* (sigma 0.12); weight 0.3 + 0.7 x sharpness. When the sharp cells cover more than 45% of the frame and the detector finds no subject box: the **region** weight takes over (below); with a box, the largest box gives d* | `where.py` `combined3` |
| region | ADE20K **class** weights, on: tree 4, grass 9, plant 17, palm 72, rock 34, mountain 16, hill 68; off (0): building, wall, house, sky, road, floor, water, earth, fence. Only in the "no subject" case above | `proto.py` |
| noise veto | a frame-wide model sigma^2 = a x L + b: the flattest 10% of 16 px patches per brightness bin over the WHOLE frame at working size (4096), non-negative least squares; each 64 px tile reads sigma at its own mean L; veto = 1 - smoothstep(5.5, 7.0, sigma), in 8-bit luma levels of the Texture-0 render AS THE APP DRAWS IT (capture sharpening, noise reduction and lens correction on; the research's own renders had none and read 1.5 times quieter, which is where 3.5/5.5 came from; re-fitted 2807, see 6d) | `nmodel.py`, `nscore.py` |
| halo cap | per 64 px tile, the Texture at which the edge overshoot of the render reaches 20 luma levels, interpolating renders at 0/100/150/200; never above 150 | `compose.py` |

Result on the 14 labelled non-mood frames: **12 right**. Every yes frame keeps Auto (Church 1385 grass 0 -> 0.82; the Bridal Veil rock passes at sigma 1.31/1.52,
it read 5.66/3.54 before the frame-wide model); Fall 1250 is vetoed to 0, Woods 5350 to 0.45, Pisgah 1188 to 0.35.

**Known misses (recorded here and in #749):** DuPond 8815. JW's "super noisy square" is local noise the frame model cannot see: its sigma there is 6.74, the frame's 3.42,
and the edit's gain does not explain it (the square's gain is 0.82 of the frame's, model x gain 2.79). No local read, no texture exemption (2796). Woods 5350 is only partly vetoed (JW's "?").
The six mood frames (church 1377/1381, witchy 0541, sunrise 4597, courthouse 2991, DuPond 8755) are **by hand**: nothing measured sees mood. Four fire as they do today; church 1377 and
DuPond 8755 newly fire from the region rule (0.37, 0.70), which the by-eye pass will judge.

## 3. Where it runs

In **Auto**, per photo, beside Auto's eight sliders and apart from Auto WB (its own button). `develop.auto.run` (`mutations/auto.rs`) reads each photo once at 256 px (`export::auto_reading`)
for the sliders. Auto Texture needs the picture at working size, so it is a **second reading** in the same task and the same ONE history change: `export::auto_texture_reading` decodes once through
`with_photo` (the lens correction and white balance the photo has, Texture at 0, and the other sliders AFTER Auto has set them at its Strength: the noise JW sees depends on Auto's exposure and shadows lift, so the reading comes after the eight sliders are decided) and gives the 4096 px Texture-0 luma for the noise model and a ~1700 px copy for the models.
Background work as Auto's is for more than SYNC_MAX photos, with the task's progress and cancel. Auto's Strength slider (#71) scales the mask's `amount`, so "Auto at 60%" is 60% of the Texture too;
`develop.auto.run { dry_run }` answers with the mask's mean amount and the share of the frame it covers. A photo's second Auto run **replaces** the Auto Texture mask it made (found by its `source`), never stacks.
Not pooled for a stack: each frame has its own map (a burst can differ by frame; if JW sees flicker, pool the map's per-region mean the way Auto pools its sliders).

## 4. How the amount reaches the pipeline: a raster-kind mask with a Texture local

**Decision: an ordinary mask with one `raster` component, carrying `local.texture = +TEXTURE_MAX`, the raster being amount/500** (alpha 0.6 is Texture +300; 200 and 150 before #799, section 6f). Not a new "texture-amount" raster type and not a texture-specific pass:

- It is exactly what the AI masks already are (`mutations/mask.rs`, `ai_mask.rs`, the catalog's `mask_rasters`, schema v18): stored once, re-rendering never runs a model, one undo step, redo works, the eye (#853 1b) turns it off,
  the heat map (#855, JW's "use this in the app", made for exactly this question of where Auto went) shows it, the Masks list names it "Auto Texture", Amount and Invert work, the Claude tools see it as any mask.
- **No shader change and no new binding**: the shader already scales a mask's local Texture by the mask's alpha; a per-pixel amount is just a smooth alpha.
- The map is smooth (24 px cells, feathered), so the 1024 px raster (`RASTER_LONG`, bilinear) is enough; one byte is 0.8 points of Texture.
- It costs one of the 8 raster layers and one of the photo's masks (`MAX_MASKS`), and the user can see and change it, which is the point.

To check first: the shader's Texture is linear in strength while the prototype blended the renders at 0/100/150/200 (linear in output); JW's by-eye pass on the APP's render settles any difference.
The raster's `source` text names the pieces and versions ("auto-texture v1: sharp-cells, depth-da2s, ade-b1, noise-frame, halo-cap, 3.5/5.5") like an AI raster's.

## 5. Pieces, and what each costs per photo

CPU times are from the research (Python, onnxruntime on CPU, a 1700 x 1134 picture) and show the order of magnitude; the app's numbers are **not measured**.

| piece | already in the app? | cost per photo |
|---|---|---|
| Texture-0 decode at 4096 + lens + white balance | the pipeline (`with_photo`); Auto reads 256 px today, so this is new work per photo | one raw decode + render, seconds (a Develop open); the dominant cost |
| sharp cells | no (`assess_sharpness` in the library is a different measure; #187's map has not landed). Port the ~40-line cell measure as the stand-in, switch to #187's map when it lands | 0.09 s |
| depth (Depth Anything V2 Small, fp16, 50 MB) | **no, a new model** for `models.rs` (a download like the others, not bundled; Apache-2.0). Adding a model to JW's installed app is his call | 1.3 s CPU, less on DirectML |
| subject boxes (RT-DETR r18) | yes: the subjects pass (`subjects.rs`) already stores boxes; read them | ~0 (0.2 s if it must run) |
| ADE20K regions | yes, bundled (B1). `ai_mask.rs` sums classes into groups; a small `class_probs` accessor is new (the app's "ground" group lumps earth and road with rock and hill, so group weights are wrong here) | 0.26 s |
| noise model | no; ~60 lines of Rust (16 px block statistics, a 13-bin NNLS for two numbers) | 0.18 s on 4096 |
| halo cap | no; needs the pipeline's renders at Texture 100/150/200 of the working picture (3 GPU renders) and a CPU edge-overshoot pass per 64 px tile | 3 renders + CPU, **unmeasured**; fallback: a fixed 150 cap everywhere (loses the per-tile cap) |
| raster + mask | yes: `mask_json`, the stored raster, one history change | ~0 |

Total: about 2 s of model time plus one working-size decode and (with the cap) three renders per photo. A folder runs as a task, as Auto does today.

## 6. Order of work (each lands alone; nothing is visible until the last)

1. Pure functions in the pipeline crate, with the 14 frames' numbers as tests: noise model + veto, region weights from class probabilities, sharp cells, the combination, the cap. Golden: the research table (sigma per frame, 12 of 14 verdicts, the Bridal Veil rock passes, Fall 1250 vetoed).
2. The depth model: a `models.rs` entry, the download, the call in `storylight-vision` (needs JW's yes to add a model).
3. `export::auto_texture_reading` and the command (`develop.texture.auto.run`, or an option of `develop.auto.run`): makes the raster, adds the mask in ONE history change, replaces its own earlier one.
4. Auto's button and Strength slider reach it; the Masks list names it; the dry run reports its coverage.
5. JW's by-eye pass on the same 20 frames rendered by the app (a page like the labels page, Auto off and on). The 3.5/5.5 edges, the 45% limit and the cap are provisional until then; Court 2983 (sigma 4.15) and Pisgah 1188 (4.90) are the two unlabelled frames nearest the veto.

## 6a. Rulings on this plan (Tech Lead 2801)

Auto Texture is PART of `develop.auto.run` (the same ONE history change, no new command, no user flag; a test-only switch is fine). MAX_MASKS is 8: a photo that is full (and has no Auto Texture mask to replace)
skips Auto Texture and says so in the result and the dry run; a user's mask is never evicted. The halo cap is a pure function in slice 1 (`auto_texture::halo_caps`); slice 3 measures its three renders in the app (per photo, in a task of 20),
and over about 1.5 s per photo the fixed 150 cap is used, with the number posted. Slice 3 also adds the linearity test: a mask with raster alpha a and local +200 renders the same as global Texture 200 x a in a flat region (if not, fix the raster mapping, not the shader).
The mask's list name is "Auto Texture". Depth Anything (slice 2) waits for JW's yes; slices 1, 3 (depth match stubbed at 1) and 4 do not.

## 6b. Slice 1 (built): `crates/pipeline/src/auto_texture.rs`

Pure `f32` functions, no GPU or model: `NoiseModel::fit/sigma`, `noise_veto`, `veto_grid`, `sharp_map`, `sharp_share`, `region_weight`, `mode`, `where_weight` (depth match and labels as arguments), `halo_caps`, `grid_field`, `amount_map`, `raster_alpha`.
15 tests, plus one ignored that reads the research's whole-frame renders: the Rust noise model reads bilt 8425 0.61 (research 0.65), Bridal Veil 7966 1.28 (1.31), 8038 1.49 (1.52), DuPond 8815 3.39 (3.42), Fall Foliage 1250 9.47 (9.48), Woods 5350 4.53 (4.53).
The golden test is the research's table of frame sigmas: 12 of the 14 non-mood verdicts, DuPond 8815 recorded as the known miss, Woods partly vetoed.

## 6c. Slice 3 (built): the reading, the mask, the cost

`develop.auto.run` makes Auto Texture part of the same ONE history change: after the sliders are decided, each photo is rendered as it will look with them (`export::auto_texture_shots`: one decode, the whole upright picture, Texture 0, the
photo's other masks on and its own old Auto Texture mask off; a 4096 px render for the noise, and four 1700 px renders at Texture 0/100/150/200 for the sharp cells, the regions and the halo cap), the rule runs
(`mutations/auto_texture.rs`), the raster (1024 px long side, amount / 500 since #799) is stored like an AI mask's, and the photo's `masks` setting goes into the same `develop.set` as its sliders (`per_photo`, over the shared ones for a stack).
With `texture: true` it is part of the run, which is then always a task (progress counts a reading and a texture step per photo). It is OFF unless asked for (`texture` defaults to false, 2807: it lands dark until JW has looked at the app's renders; Auto on import never runs it). A photo with 8 masks and no Auto Texture of its own is
skipped and the reply says so (`results[].texture.skipped`, also in the dry run, which stores nothing); so is a photo whose render or region model fails, which keeps its sliders. `develop.auto.strength.set` moves the mask's Amount with the sliders.

Measured in the app, 4 real raws (R5, 45 MP), warm, CPU and GPU of the dev machine, per photo: decode + five renders 2.2 s (the working-size render 1.0 s, the four fit renders 0.66 s), the region model 0.2 to 0.5 s (the first photo of a session pays the model's open, about 0.5 to 12 s),
the rule 0.5 s (it was 6.6 s before the Gaussians ran in parallel and the grid fields were blurred at an eighth of the size; the numbers did not change). **The three extra renders for the halo cap cost about 0.5 s a photo, under the 1.5 s line, so the cap stays.** About 3.3 s a photo, a task of 20 about a minute.
Slice 3 also pins by test that a mask of alpha a with a Texture local of +200 renders exactly as the global slider at 200 a (GPU, three alphas, 0 levels of difference), so the raster mapping is right and the shader is untouched.

**What this shows about the veto's numbers (for the by-eye pass).** The research renders were the raw with Texture only; the app's render has the raw's default capture sharpening, colour noise reduction and lens correction on, and reads noisier: the frame-wide noise (median brightness) of the labelled frames in the app's render is
yes frames 1.8 to 3.3 (Biltmore 8425 1.76, 8465 2.10, 8265 2.78, 8266 3.30, Bird 2.14, Bridal Veil 2.07 and 2.37, Fall Foliage 1222 3.33) but Pisgah 1038 4.14 and Church 1385 5.32 (the church's noise grows with brightness; its grass is dark and reads about 3), and no frames DuPond 4.84, Woods 7.2,
Pisgah 1188 8.9, Fall Foliage 1250 16.1 (the three worst get no Texture at all; DuPond gets some). The order is as in the research; the edges 3.5/5.5 sat too low on the app's render, so they were re-fitted (6d).
The detector boxes come from the analysis cache, which a dev shell does not see (virtualised AppData), so in these measurements the Biltmore bird frames (8265, 8266) read as "region" mode (little Texture) and not as "subject-box" mode; in the app they use their stored boxes.

## 6d. The veto re-fitted on the app's render, landed dark, the app-pass page (2807)

Fitted on the app's own render of the 14 labelled frames, per tile in the window JW judged (`E:esearch<9ppitedges.py`): the yes frames read 1.8 to 4.1 (church 3.6), Fall Foliage 1250 16.0, Pisgah 1188 8.9, Woods 5350 7.3, DuPond 4.8.
The Tech Lead's target (yes frames keep a veto of 0.9 or more, those three at 0.2 or less) is met by many pairs; **5.5 / 7.0** was ruled: yes frames all 1.00, Fall 1250 0.00, Pisgah 1188 0.00, Woods 0.04. DuPond 8815 stays the known miss (veto 1.0; at 4.0/6.0 it would be 0.62). The golden test now carries the app's sigmas.
The region's edge was a staircase (the labels are an 18 px grid at the fit size), so region mode feathers the where-weight by 10 px. `texture` defaults to false. The page of the app's own pictures for JW is made by the ignored test `the_apps_own_pictures_for_the_pass`
(Auto's sliders from its own reading, with and without the mask, the raster put on the engine by hand) and `E:esearch<9pp-pass	exture-app-pass.html`.

## 6e. The re-rule (Tech Lead 2883, JW 2813 'lean toward sharpening more' and 2816 'noise' = clutter)

JW's 'noisy' frames were busy pictures, not noisy sensors, which the frame-wide noise model cannot tell apart, so the rule leans toward Texture and keeps only the blatant case:
(1) the **sensor-noise veto edges are 9 / 13** (VETO_LO/VETO_HI; Fall Foliage 1250 at 16 and Roadside 8363 at 12 are stopped or nearly, the yes frames at 1.8 to 4.1 are untouched);
(2) with a **subject box** (the largest person or animal RT-DETR found at 0.5 or more, and every face; ignoring specks) the Texture is **full inside it**, the box's edge feathered over 5% of its own width and height (`subject_mask`, `apply_subject`), and the where-weight is **halved outside it**;
(3) the **where floor is 0.5** (`0.5 + 0.5 x sharpness`, was `0.3 + 0.7 x`); (4) **no depth model**, the weight stays 1; (5) the golden test is re-based: every yes frame keeps Texture, Fall 1250 is off, the Bridal Veil rock and the Church grass are on and its building and sky are 0 (region mode, no box);
(6) **`texture` defaults to TRUE** in `develop.auto.run` (not on import). **Clutter cases this rule does not detect, recorded in #749:** DuPond 8815 (app sigma 4.8), Woods 5350 (7.3) and Pisgah 1188 (8.9): their veto is 1.0 now.
Turning it on by default is a look change: it lands, then JW checks it by eye in the next build. The per-frame means before and after for the 25 app-pass frames: the 'before' is in `E:esearch<9pp-passefore_means.txt`; the 'after' needs the app's renders (GPU), so it waits until Storylight is closed.

## 6f. The Texture slider goes to +500 (#799, JW 159): Auto Texture's units

The slider's top is +500 (`TEXTURE_MAX` 5.0 in Rust and the shader): +100 is Lightroom's (measured 2026-11-08 at 1:1, the effect 1.05 times Lightroom's on average, so the gain 0.30 did not move) and the gain then climbs straight to 2.0 at +500, the strength Storylight's +100 had before #823.
Auto Texture keeps its ABSOLUTE strength: its old 100/150/200 were the gains 0.30, 1.15 and 2.0, which are now +100, +300 and +500, so `FIT_MAX` is 300, the halo cap is read from renders at `CAP_LEVELS` (100, 300, 500; `export::auto_texture_shots` renders Texture 1, 3 and 5), the mask's Texture local is the slider's top (+500) and the raster is the amount over 500
(`SLIDER_MAX`; a byte is 2 points). No stored mask is migrated (pre-release): an Auto Texture mask made before this reads 2.5 times too weak until Auto is run again.

## 7. Not decided

- Pooling across a burst (section 3).
- A local noise read for DuPond-like frames is **not** built (2796: no texture-exemption heuristic).
- #187's sharp map replaces the stand-in when it lands; the weights 0.3/0.7 and sigma 0.12 are the prototype's, to refit against it.
