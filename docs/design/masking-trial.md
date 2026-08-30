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
