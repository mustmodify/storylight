# Content-aware masking: the trial

**Status:** a trial, run 2026-08-29/30 by the masktrial session. Nothing in
the app uses it. JW wants masks selected by content (sky, foliage, person,
skin, water, building) with pixel-accurate edges: the leaves of a tree
without the sky showing through between them, and the inverse, a sky mask
that excludes every leaf. The product direction under discussion (not
decided) is a SMALL model in the app plus an optional LARGE download, the app
recommending one from measured speed. This trial measures, on JW's photos and
this machine (RTX 2060 6 GB, i5-11600KF 6c/12t, 32 GB, Windows 11), how much
better large is than small for masking, and at what cost.

The **recommendation at the end is an AI recommendation for JW to rule on**
(also in @docs/DECISIONS-TO-REVIEW.md).

## What was built

All in `crates/vision` (still outside the workspace's `default-members`;
nothing depends on it; build with `-p storylight-vision`), added beside the
person-detection code:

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
| b1, l2 | 768 x 512 (landscape) or 512 x 768, short side 512 as the authors evaluate | 96 x 64 logits x 150 | RESULT_STRICT_EVIT |
| m2f | same sizes (the HF processor default is 384; 512 kept for parity) | 192 x 128 x 150 | RESULT_STRICT_M2F |
| brn_lite, brn | 1024 x 1024, stretched | 1024 x 1024 logit | RESULT_STRICT_BRN |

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
