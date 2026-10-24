# Content-aware masking: the trial

**Status:** a trial, run 2026-08-29/30 by the masktrial session (crate and doc landed; results below are from one run on 31 frames). Nothing in
the app uses it. **ON HOLD (#176): JW's ruling waits on findings this doc did
not carry.** The review found (1) the sky colour key returns nothing on darker
skies, including a deep-blue daytime sky, not only night or storm ones, so
"the key fixes it" and recommendation 1 hold for bright skies only; (2) the
DirectML times quoted are medians of three back-to-back runs on one frame,
and per frame, in the loop, they are m2f 565 ms, b1 278 ms, l2 451 ms, which is
what recommendation 3 should be read against; (3) the rest of #176 (the
dataset licence terms, memory for the refine step, panics in segment.rs). JW wants masks selected by content (sky, foliage, person,
skin, water, building) with pixel-accurate edges: the leaves of a tree
without the sky showing through between them, and the inverse, a sky mask
that excludes every leaf. The product direction under discussion (not
decided) is a SMALL model in the app plus an optional LARGE download, the app
recommending one from measured speed. This trial measures, on JW's photos and
this machine (RTX 2060 6 GB, i5-11600KF 6c/12t, 32 GB, Windows 11), how much
better large is than small for masking, and at what cost.

The **recommendation at the end is an AI recommendation for JW to rule on**
(also in @docs/old/decisions-2026-10.md).

## What was built

All in `crates/vision`, added beside the person-detection code. Since
wt/subjects (2026-08-30) the crate is a dependency of `storylight-library`,
so these modules compile into the app, but nothing in the app calls them;
only the `mask_trial` example does:

- `ade20k.rs`: the ADE20K-150 label list (every semantic model here outputs
  it) and six groups: **sky** (sky), **foliage** (tree, grass, plant, field,
  flower, palm), **person**, **water** (water, sea, river, fountain, pool,
  waterfall, lake), **building** (wall, building, house, skyscraper, hovel,
  tower, column, bridge), **ground** (earth, mountain, rock, sand, hill,
  land, path, road, dirt track). ADE20K has no snow or skin class.
- `segment.rs`: running a semantic model (`Semantic`: ImageNet-normalised
  input, `[150, h, w]` scores out) and BiRefNet (`Foreground`: 1024 x 1024
  in, one logit per pixel out); `group_probs` turns scores into one *soft*
  0..1 map per group (softmax of logits, or probabilities as given, summed
  over the group's classes); `argmax` gives the class map.
- `refine.rs`: the colour **guided filter** (He, Sun, Tang), in its fast
  form: the coefficients are fitted on the photo shrunk to a 2048 px working
  size, then applied to the full-resolution pixels (`Guide::apply_window`),
  so a refined edge lands on the full-resolution photo's edge, and any crop
  can be computed from its own pixels alone.
- `tile.rs`: an overlapping tile grid and a feathered stitch (no seams where
  tiles agree, a blend across the overlap where they don't); used to run the
  small model at twice its size (`b1t` below).
- `crates/ingest`: `preview_rgb_full`, the full-size embedded preview
  (8192 x 5464 for the R5) with the same `looks_like_raw` + `catch_unwind`
  guards as `preview_rgba8`, for the 100% crops.
- `examples/mask_trial.rs` + `mask_trial.list`: the run (below).
- `export-seg-models.py`: converts the two PyTorch-only models to ONNX and
  checks every file against PyTorch with ONNX Runtime before keeping it.
- Models: `crates/vision/MODELS.md` (URL, size, sha256, licence; none in
  git) and `crates/vision/fetch-models.ps1`.

## The candidates, and why these

Licence rule for this trial (JW, 2026-08-29, relayed): Storylight stays
GPLv3, so model code and weights must be GPL-compatible (MIT, Apache-2.0,
BSD, or (A)GPL); non-commercial, research-only or no-derivatives weights are
out. Each licence below was read from the source's own LICENSE file or model
card, not from a blog. (The training datasets, ADE20K and BiRefNet's DIS5K
and others, have their own terms of use; whether those bind the weights is a
legal question this trial does not answer.)

| Id | Model | Kind | Params / file | Licence (weights; code) | Source |
|---|---|---|---|---|---|
| `b1` | EfficientViT-Seg **B1**, ADE20K | semantic, 150 classes, logits at 1/8 | 19.3 MB | Apache-2.0; Apache-2.0 | huggingface.co/han-cai/efficientvit-seg (the author), code github.com/mit-han-lab/efficientvit |
| `l2` | EfficientViT-Seg **L2**, ADE20K | same | 206 MB | Apache-2.0; Apache-2.0 | same |
| `m2f` | **Mask2Former** Swin-L, ADE20K semantic | semantic, mask transformer; per-class shares at 1/4 | 913 MB (866 MB weights) | MIT (repo LICENSE, Meta 2022); MIT | huggingface.co/facebook/mask2former-swin-large-ade-semantic via `transformers` (the HF card says "other"; it was written by HF, the authors' repo says MIT) |
| `brn_lite` | **BiRefNet_lite** (Swin-T) | foreground / salient object, 1024 x 1024 | 224 MB | MIT; MIT | huggingface.co/onnx-community/BiRefNet_lite-ONNX (conversion of ZhengPeng7/BiRefNet_lite) |
| `brn` | **BiRefNet** (Swin-L) | same | 973 MB | MIT; MIT | huggingface.co/onnx-community/BiRefNet-ONNX (of ZhengPeng7/BiRefNet) |

Plus three refinements that are not models: `+gf` (the fast guided filter,
coefficients at 2048 px, radius 16, eps 1e-3), `+gff` (the guided filter at
full resolution over the crop, radius 8, eps 1e-4) and `+key` (sky only: a
colour key inside the mask, then `+gff`; `refine::colour_key`), and `b1t`
(the small model at twice its size, short side 1024, in 768 x 512 tiles
overlapping by 128 and stitched).

URLs, byte sizes and sha256 of every file: @crates/vision/MODELS.md.

Why these:

- **Small semantic: EfficientViT-Seg B1.** The smallest permissive ADE20K
  model with published weights (ADE20K mIoU 42.8 by its authors), 19 MB, and
  its bigger sibling L2 (50.7) makes a same-family small/large pair. ADE20K
  (150 classes) is the dataset that has sky, tree, plant, grass, flower,
  person, water, river, sea, waterfall, building, wall; Cityscapes models
  (PIDNet, DDRNet: MIT) have no water.
- **Large semantic: Mask2Former Swin-L** (ADE20K mIoU ~56-57 by its authors),
  the strongest permissive ADE20K checkpoint found; MIT.
- **Fine edges on people: BiRefNet** (MIT), trained for high-resolution
  dichotomous segmentation (hair, lace, thin structures); lite and full make
  a small/large pair. It segments "the subject", not a class, so it answers
  "person" only.
- **Excluded on licence:** MaskFormer (all `onnx-community/maskformer-*-ade`
  exports; github.com/facebookresearch/MaskFormer is CC BY-NC 4.0), SegFormer
  (NVIDIA's non-commercial licence), Sapiens body-part segmentation (CC BY-NC
  4.0).
- **Not tried, with reasons:** OneFormer (MIT, ADE20K 57-58) has no ONNX
  export and needs a text-task input; SAM 2 / EfficientViT-SAM (Apache-2.0)
  are prompt-driven and return a 256 x 256 mask per prompt, so they would
  need the semantic mask to prompt them and would still need the same edge
  refinement (left for a follow-up if the semantic route falls short);
  UperNet ConvNeXt (MIT) and BEiT/DPT ADE20K (Apache-2.0) sit between L2 and
  Mask2Former in quality. **Skin**: no permissive ADE20K-style model has a
  skin class; a human-parsing model would be its own trial.

### Inference needs (as run)

| Model | Input | Output | Runs fully on DirectML (`strict_gpu`)? |
|---|---|---|---|
| b1, l2 | 768 x 512 (landscape) or 512 x 768, short side 512 as the authors evaluate | 96 x 64 logits x 150 | No: with `strict_gpu` the session is refused ("graph nodes assigned to the default CPU EP"); without it, it runs on DirectML with those nodes on the CPU (which nodes was not checked) |
| m2f | same sizes (the HF processor default is 384; 512 kept for parity) | 192 x 128 x 150 | No, same as b1 / l2 |
| brn_lite, brn | 1024 x 1024, stretched | 1024 x 1024 logit | Yes, the session builds strictly; but **the first run removes the GPU device** (below) |

Each semantic model is exported once per orientation at a fixed size: the
tracing exporter bakes shape-dependent steps in, and dynamic-size exports of
both families gave wrong answers at the other orientation (max difference
from PyTorch 0.23 for EfficientViT, 0.39 for Mask2Former), which
`export-seg-models.py` now checks for and refuses. The kept files match
PyTorch to 1e-4 (EfficientViT) and 5e-6 (Mask2Former).

Tiling for high resolution: the models see the photo at 512 px short side
(BiRefNet 1024). Their masks are 85 (b1, l2), 43 (m2f) or 8 (BiRefNet) full
resolution pixels per mask pixel on an 8192 x 5464 R5 frame. `b1t` tests
whether running the small model tiled at 2x helps.

## The test set and the run

31 frames, all CR3, all decoded (`crates/vision/examples/mask_trial.list`):
JW's 11 Witchy frames (`_T1A0001 0091 0571 0691 9103 9133 9373 9463 9553
9673 9823`: forest canopy, sky through leaves, backlit sun, Em in a white
dress and a witch's hat), and 4 each, evenly spread, from Mt Mitchell Sunrise
Sunbeams (`7292 7295 7298 7301`), Maple Morning 25 (`8139 8287 8436
8584`: horses, snow, bare trees against sky; no building in these four),
Estatoe Falls (`9023 9036 9048 9059`), Roadside Flowers (`8227 8279 8330
8382`) and Sunset July 26 (`5792 5797 5803 5808`).

```
cargo run --release -p storylight-vision --example mask_trial -- --providers cpu --bench 3
```

Per frame: the full embedded preview is decoded once (8192 x 5464, upright),
shrunk to 2048 px, every model runs on that, then each model's group masks
are refined. Output (not in git) in
`C:\Users\jw\storylight\trial-out\mask\` (the main checkout; made in the
trial worktree and copied):

- `crops\<group>_<frame>_<n>_<kind>.jpg`: **40 crops of 512 x 512 photo
  pixels at 100%**, one cell per model and refinement. Shown: the photo where
  the mask selects it, dark blue where it doesn't, so a leak shows as photo
  where it shouldn't be (a branch inside a sky mask) and a bite as dark
  where photo should be. The windows are picked automatically where the best
  semantic model's mask has the most boundary: `sky-leaves` (sky boundary
  with foliage present), `upper-person` (person boundary in the top third
  of the person: hat, hair, arms), `dress-foliage` (person boundary lower
  down, with foliage present), `water`, `building-sky`.
- `sheet_<variant>_NN.jpg`: contact sheets, 12 frames each, every group
  coloured where it is the most likely group and over 0.5 (sky blue,
  foliage green, person pink, water cyan, building orange, ground brown);
  `frames\` holds the same at 1024 px.
- `timings.csv`, `coverage.csv` (mean of each 0..1 mask = fraction of the
  frame), `summary.txt`; `gpu\` holds the per-model DirectML runs.

## Timings

Release build, warm (one warm-up run), this machine, JW's app open.
Milliseconds. "Back-to-back" = the median of 3 runs in a row on one frame;
"loop" = the median over 31 frames, each after ~0.7 s of decoding.

| Model | File | CPU back-to-back | CPU loop (run only) | DirectML back-to-back | Session creation CPU / DirectML |
|---|---|---|---|---|---|
| b1 (small) | 19 MB | **127** | 128 | **79** | 80-170 / 220-570 |
| b1t (b1, 6 tiles at 2x) | same | 1152 | 1164 | 753 | same session |
| l2 | 206 MB | 884 | 877 | 212 | 450-510 / 700-840 |
| m2f (large) | 913 MB | 3046 | 2951 | **355** | 2.9-3.4 s / 3.5-4.5 s |
| brn_lite | 224 MB | 6781 | 5679 | **fails** | 2.7 s / 2.7-3.8 s |
| brn | 973 MB | 11858 | 11659 | **fails** | 4.7 s / 4.5-7.4 s |

Per frame, in the loop (DirectML, each frame after its decode, not
back-to-back): **b1 278 ms, l2 451 ms, m2f 565 ms**. The back-to-back column
above is the best case, a warm GPU on one frame.

Each DirectML model was timed in its own process (`trial-out\mask\gpu\`);
running all five in one process, BiRefNet's first run **removed the GPU
device** (`887A0005 The GPU device instance has been suspended`) and every
later DirectML session in that process fell back to the CPU. Alone, BiRefNet
lite and full did the same on their first run. No display-driver reset was
logged in the System event log at the time, so it looks confined to the
trial's process; whether JW's open app noticed was not checked. VRAM in use
before the runs was 2.1-4.4 GB of 6 GB (JW's app and others).

| Other step | Time |
|---|---|
| Full-size preview decode (`preview_rgb_full`, 8192 x 5464) | median 260 ms (p90 465) |
| Shrink to the 2048 px working size | 482 ms |
| Group masks from scores (softmax, sum) | ~8 ms |
| Fast guided filter coefficients (`+gf`), all groups of one model | b1 2.5 s, m2f 1.8 s, BiRefNet 0.6-0.8 s (6 / ~5 / 1 groups) |
| ... applied to one 45 MP frame | 1.06 s |
| Full-resolution guided filter (`+gff`, r 8) | 202 ms per megapixel, one thread: **~9 s per 45 MP mask** |
| Colour key + full-res filter (`+key`, radius 128) | ~335 ms per megapixel: **~15 s per 45 MP mask** (corrected, see below) |

*Correction (2026-10-11, #375).* The first run reported 721 ms per megapixel and ~32 s per 45 MP for `+key`. The example divided both rows'
times by the `+gff` window, (side + 4 x radius + 4) squared, but `+key` pads each side by another key radius (128), so it processed about
0.646 MP where it divided by 0.300 MP: the figure was overstated by about 2.15x. Re-derived, not re-run (assuming the cost is linear in
area, 721 x 0.300 / 0.646): about 335 ms per megapixel and about 15 s per 45 MP mask. `+gff` was right (its margin is the divisor's).
`mask_trial.rs` now divides by the window it processed, so the next run reports the true figure; the masking decision (on hold, #176) should
use these numbers until then.

The refinement numbers are single-threaded, unoptimised Rust (f32 box
filters, the colour 3x3 inverse per pixel); they are an upper bound, not a
measure of what it would cost done properly (threads, or a GPU pass, which
is 4 box filters and a per-pixel solve).

DirectML vs CPU results: on the 4 frames timed on DirectML, every group's
coverage matched the CPU's to 4 decimals for b1, l2 and m2f.

## Findings, by my inspection of the crops

Paths are under `C:\Users\jw\storylight\trial-out\mask\crops\`.

### Sky through leaves and branches (JW's example)

- **No model's raw mask separates leaves from sky at full resolution.** b1
  and l2 give a soft sky mask of about 0.5-0.8 over whole patches of canopy,
  so leaves, twigs and trunks are half-selected
  (`witchy__T1A0571_1_sky-leaves.jpg`, `biltmore__T1A8287_1_sky-leaves.jpg`:
  every branch visible inside the b1 and l2 sky). Mask2Former is better at
  the large scale: it excludes the thick branches and the trunk in
  `biltmore__T1A8287`, but its sky still covers the twigs and its edge is
  a ~50 px soft ramp. At the treeline (`sunset__T1A5797_1_sky-leaves.jpg`)
  all three leave a 60-150 px halo where leaves are part-selected.
- **The guided filter alone helps only at a simple edge.** Over a patch of
  twigs-and-sky the mask is flat (the model says "sky" everywhere in it), so
  there is no edge for the filter to move: `+gf` and `+gff` look like the raw
  mask in `biltmore__T1A8287` and `witchy__T1A0571`. At a treeline against
  an even sky (`sunset__T1A5797`) the fast filter (`+gf`, radius 64 photo
  pixels) does pull l2's and m2f's halo onto the leaves, but not b1's, whose
  ramp is wider than the window; the full-resolution one (`+gff`, 8 px)
  sharpens only within its radius, much less than the halo.
- **The sky colour key (`+key`) fixes it on bright skies, and makes the small
  model as good as the large one for this there. On darker skies it returns
  nothing, including a deep-blue daytime sky (found in review; ON HOLD, #176).** Keyed against the local sky colour, every
  branch and twig drops out of the sky mask and the sky between them stays
  in (`biltmore__T1A8287`), the bokeh discs of sky through the canopy are
  selected and the leaves and trunk are not (`witchy__T1A0571`), and the
  treeline is crisp (`sunset__T1A5797`; the few specks of sky inside the
  canopy there stay out). **b1+key, l2+key and m2f+key look
  nearly the same in every sky crop**, because the edge now comes from the
  photo's colours, not the model. The inverse (foliage without the sky
  through it) is the foliage mask times one minus the keyed sky; not drawn.
- Where the key bites: a sky whose colour changes a lot within ~130 px
  (`witchy__T1A9133_1_sky-leaves.jpg`: white near the sun to deep blue) loses
  the deeper-blue patches at their centres; the spread was widened from 0.1
  to 0.2 for this (0.1 lost more), and the twigs in `biltmore__T1A8287` stay
  out at 0.2. Defocused leaf edges (half sky, half leaf) end up part-selected,
  which is right for a soft photo. Blown highlights read as sky
  (`estatoe__T1A9036_1_sky-leaves.jpg`, where m2f calls the top of a blown
  white background sky and the bottom not; the key cleans the leaves in front
  of it either way). The key assumes the sky is the brightest thing near it:
  a night sky, a dark storm sky and, as review found, a deep-blue daytime sky
  all break the assumption.
- `b1t` (tiled at 2x) did not sharpen anything visibly and is 9x the cost.

### People: Em's hat, hair, arms, white dress

- **Semantic models are not usable for a person mask edge.** b1, l2 and m2f
  all give a soft person mask that leaks 30-60% of the background bokeh
  around the hat and arms (`witchy__T1A0571_3_upper-person.jpg`,
  `witchy__T1A9373_2_upper-person.jpg`), and none of their refinements fix
  it.
- **BiRefNet is in a different class**: the hat edge, the arm and the fine
  arm hair follow the photo closely, and the bokeh behind is out
  (`witchy__T1A9373_2_upper-person.jpg`, `witchy__T1A0571_3_upper-person.jpg`).
  With the full-resolution guided filter (`brn_lite+gff`) the edge is crisp
  at 100%, including the fuzz of the felt hat. **BiRefNet full is not visibly
  better than BiRefNet lite** in any person crop I looked at, at twice the
  time and four times the size.
- **The fast guided filter hurts a good mask.** `brn_lite+gf` and `brn+gf`
  pull bright bokeh discs into the person mask (`witchy__T1A0571_3`,
  `witchy__T1A9373_2`): at 2048 px with radius 16 (64 photo pixels) the
  window spans the edge and the bright discs. Small-radius, full-resolution
  filtering (`+gff`) is the one to keep.
- **Ferns in front of the dress** (`witchy__T1A9553_1_dress-foliage.jpg`):
  BiRefNet cuts the fern out of the dress as a blob (fronds not separated,
  gaps between fronds lost); the semantic models leave the fern half-in.
  None gets the fronds right; this is the hardest case in the set.
- `b1t` (tiled) lost Em entirely in one dress crop (`witchy__T1A9553_1`: a
  tile showing only dress and fern has no context to call it a person).
  Tiling a semantic model loses context; it is not a way to more detail.

### Whole-frame labels (contact sheets)

- **Here the large model is clearly better.** `sheet_m2f_02.jpg` vs
  `sheet_b1_02.jpg`: Mask2Former's regions are clean (Mt Mitchell: every
  trunk foliage, the ground ground; Estatoe: the waterfall and pool water
  end to end). b1 labels Biltmore's horses as **person** (`_T1A8139`), the
  snow around a horse as **water** (`_T1A8436`), breaks the Mt Mitchell
  forest floor into blobs, and misses most of the upper waterfall in
  `_T1A9036`. l2 sits between (coverage differences from m2f below).
- Mean absolute difference in coverage from m2f, over 31 frames: b1 sky
  0.025, foliage 0.091, person 0.010, water 0.022, ground 0.083; l2 sky
  0.017, foliage 0.065, person 0.005, water 0.009, ground 0.043 (largest
  single-frame differences 0.38 foliage, 0.29 water for b1). A coverage
  difference is not an error rate; m2f is the reference only because it
  looked best.
- Both miss things the categories can't express: snow is ground or water
  (no snow class); flowers are foliage (the flower class is in the foliage
  group); water running over rocks is one "water" region including the rocks
  (`estatoe__T1A9048_1_water.jpg`), not the water threads.

## Small vs large, for masking

- **For edges, large is not the answer.** Neither the 913 MB Mask2Former nor
  the 973 MB BiRefNet produces a better edge than its small counterpart once
  the edge is refined against the photo: the sky key makes b1 match m2f at
  the sky edge, and BiRefNet lite matches BiRefNet full on people.
- **For "which region is what", large is clearly better**: m2f's labels are
  right where b1's are wrong (horses as person, snow as water, a waterfall
  missed). That matters for one-click "select water / ground / building",
  less for sky (b1 sky coverage differed from m2f's by 2.5 points on
  average) and person (where BiRefNet is used instead).
- **Cost:** m2f is 47x b1's file size, ~24x its CPU time (3.0 s vs 0.13 s)
  and 4.5x on DirectML back-to-back (355 vs 79 ms: three runs in a row on one frame, n=3, so the GPU stays clocked up; per frame 565 vs 278 ms, 2x; the cold path and a per-frame DirectML loop were not measured, so session creation plus first-run time is the test of whether a machine can use it on demand),
  plus a 3-4 s session start. BiRefNet
  is the expensive one either way: 5.7 s (lite) on the CPU, and it could
  not run on DirectML on this 6 GB card with the app open.

## Recommendation (AI recommendation, for JW to rule on)

1. **Ship small: EfficientViT-Seg B1 (Apache-2.0, 19 MB) in the app** (held:
   the key below fails on darker skies, #176) for
   sky, foliage, water, ground, with the **sky colour key + full-resolution
   guided filter** as the edge step. On JW's frames this gives the sky mask
   he asked for (leaves and twigs out, sky between them in) at small-model
   cost: 0.13 s for the model; the refinement needs real engineering
   (threads or a GPU pass) before its cost is known.
2. **Person / subject: BiRefNet lite (MIT), not full**, at 1024, with the
   full-resolution guided filter. 224 MB fp32 (an fp16 export of 115 MB
   exists, untried), ~5.7 s on the CPU per frame, so it belongs to "on
   request" (when the user asks for a subject mask), not a background pass.
   Do not use the fast 2048 px guided filter on it.
3. **Optional large download: Mask2Former Swin-L (MIT, 913 MB)** for better
   region labels (water, ground, the "which thing is this" question), at 3 s
   CPU / 0.35 s DirectML back-to-back (0.57 s per frame). Recommend it on machines where DirectML runs it in
   well under a second per frame; on this one it did (565 ms per frame, 355 ms
   back-to-back). Not BiRefNet full: no
   visible gain over lite.
4. **Masks are computed on demand when a mask is created, not in the
   background analysis pass**, except perhaps the small model's sky/foliage
   coverage if a feature wants it (0.13 s on the 2048 px image the analysis
   already decodes).

What would change this: frames where b1's sky is wrong at region scale
(then the key has nothing right to start from); JW finding the key's
cut-outs too hard or too soft (its spread is one number); a run of
BiRefNet on DirectML that works (fp16, smaller input, or with the app
closed), which would make the subject mask fast; an L2-class model at a
lower cost showing Mask2Former's labels (not tried: B2, B3).

## A mask is an edit: record what made it

A mask an AI model makes is part of the edit, and re-rendering must give the
same mask. So whichever model is chosen, the stored mask records: **model
id, model file sha256** (MODELS.md has them), **input size and
preprocessing version, the refinement and its parameters** (guided filter
radius / eps, key radius / spread) and the **group or class set**. What
this trial shows about that:

- The refinement changes the mask far more than the model choice does at
  the edges (b1+key vs m2f+key are close; b1 vs b1+key are far apart), so
  the refinement parameters must be recorded as carefully as the model.
- DirectML and the CPU gave the same coverage to 4 decimals here, but that
  is not bit-identical, and ONNX Runtime does not promise it across
  providers, versions or GPUs. So the safe design is to **store the
  computed mask** (or its refined, vectorised form, as @docs/design/masking.md
  §3 suggests) with the edit, and use the model record to say how it was
  made and to recompute only on request, rather than recomputing on every
  render.
- Exports are local (`export-seg-models.py`); their hashes are this
  machine's, and a re-export may not be byte-identical, so a shipped model
  must be one fixed file, hashed, never re-exported per machine.

## Tests

`cargo test -j 2 -p storylight-vision`: 31 pass (17 from the person trial,
14 new), without models or a GPU. Each new one was seen failing by breaking
the code on purpose: sky put in two groups; argmax picking the minimum;
softmax without normalising; the short side swapped; one mean/std for all
channels; the box mean dividing by the full window at the edges; bilinear
resizing without centre alignment; the guided filter without its `a` term
(a plain blur); the fast filter applied to working-size pixels; the last
tile not ending at the image edge; no feather between tiles; the colour key
removed. Each break turned exactly the matching test red (the box-mean
break also turned the guided-filter test red, which uses it).
`group_probs_shares_out_probabilities_and_skips_ungrouped_classes` was
rewritten when Mask2Former's scores turned out to need sharing out and was
not separately broken.

## Not verified

- All judgements are mine, from the crops and sheets, on 31 frames from 6
  shoots, one photographer, one camera. The crop windows were picked
  automatically on m2f's mask, which may favour edges m2f found.
- The refinement timings are of unoptimised single-thread code; the app's
  cost is unknown until it is built properly.
- The colour key was tuned on the same test frames it was judged on (no held-out set). Not tried: closed-form matting and dense-CRF
  refinement, which should be compared with it before JW rules on recommendation 1.
- Whether BiRefNet's DirectML failure is VRAM (the card was 35-70% used by
  other programs) or something in the export; whether it affected JW's app.
- Which nodes of the semantic models run on the CPU under DirectML.
- fp16 BiRefNet, EfficientViT B2/B3, SAM 2 / EfficientViT-SAM, OneFormer.
- Nothing ran inside the app. No mask feature uses any of this yet.
- The todo store (dev tools) was not reachable from this session
  (`storylight-mcp call` says unknown tool), so the pointer is a line under
  #151 in `docs/old/TODO-2026-08-29.md` (the import source) instead of a
  `todo_add`.