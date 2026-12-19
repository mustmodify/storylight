# HDR WP3 — the engine spike: harness design

**Status:** v1 (2026-09-05), planner. Detail for WP3 of
@docs/design/hdr-merge-plan.md (v1.2). The spike's **report** goes to
`docs/design/hdr-merge-spike.md` (plan step 7); this file is the design the
harness is built from. Time box: 3 working days, then the report, whatever the
state. Needs WP1 (rawler 0.8) landed; needs nothing from WP2.

## 0. Two findings that change the plan (read first)

1. **Storylight cannot develop a float DNG today.** `crates/pipeline/src/lib.rs`
   converts `RawImageData::Float` to `u16` by truncation at three sites
   (`decode_raw` ~1939, the stats path ~2597, `demosaic_half_with` ~2683), its
   Bayer detection at ~1933 requires `Integer` data, and the GPU path uploads
   the mosaic as `R16Uint` (~1992). A float DNG holding 0.0–1.0 (+headroom)
   would read as zeros. So plan step 4's "opens and can be developed in
   StoryLight" has a code dependency the plan did not name. Recommendation
   (§6, Q1): the spike makes the **CPU half-size path** (`demosaic_half_with`,
   used by slcli, the contact sheet and the stats pass) float-aware — about 30
   lines — and that is what "opens in Storylight" means for WP3. The GPU
   Develop path (R32Float upload, `demosaic.wgsl`) is WP6.
2. **Sign error in plan step 2.** The plan says scale by `2^(ev_base − ev_frame)`.
   Radiance from a frame is `E_i = lin_i · 2^(ev_i − ev_base)`: a darker frame
   (higher EV) is multiplied **up**. Apply as plan v1.3 (§8).

## 1. Deliverable

`crates/pipeline/examples/hdr_spike.rs` (pipeline has rawler, the colour code
and `demosaic_half_with`), run as:

```
cargo run -p storylight-pipeline --release --example hdr_spike -- <out_dir> <raw> <raw> <raw> [more raws]
```

- `out_dir` is **outside any collection** (plan rule, #207). Default when
  omitted: the OS temp dir under `storylight-hdr-spike/`.
- Roles come from `storylight_library::brackets::detect` over `Shot`s built with
  `storylight_ingest::capture::read_exif` + `rawcheck::ev100`; the harness
  refuses to run if the files are not one bracket with ≥ 2 mergeable raws, and
  it never reads a `Result`/`Ignored` file as an input. (Add
  `storylight-library` as a dev-dependency of pipeline if it is not one.)
- Writes: `<base stem>-SL-HDR.dng`, `report.json`, and PNGs (§5). Appends one
  row per run to `runs.tsv` in `out_dir`.

Test sets, all in `<photo library>\<collection>\Juniper Picnic 91, 2026`: the first set
`_T1A5811..5813.CR3` (JPG `5814`), then one with water or leaves and one with a
blown sky, chosen by eye from the camera JPGs; name them in the report.

## 2. Decode and linearise (per frame)

`rawler::decode_file(path)` → `RawImage` with `data: Integer(Vec<u16>)`,
`width`, `height`, `cpp == 1` (refuse otherwise), `camera.cfa` (RGGB on the
R5; use `cfa.color_at(row, col)` as `cfa_quad_offsets` does, never a string
table), `blacklevel.levels` (per CFA channel, `Rational`), `whitelevel.0`
(per channel `u32`), `wb_coeffs`, `color_matrix`, `active_area`/`crop_area`.

Per pixel, channel `c = cfa.color_at(y, x)`:

```
lin = (v − black_c) / (white_c − black_c)          // f32, may be < 0 (noise) — keep, do not clamp
clipped_hi = v >= white_c − margin_c               // margin_c = 2% of (white_c − black_c)
crushed    = v <= black_c + 4·σ_read               // σ_read from §2.1; start with 2% of range if not measured
```

All three frames have the same geometry (same body, same crop). Keep the
`active_area` of the Base; treat pixels outside it as missing.

### 2.1 Noise floor (cheap, for the weights and the ghost test)

From the **darkest** frame's black-masked area if `blackareas` is non-empty,
else from the 1% darkest pixels of the Base: `σ_read` = their standard
deviation in raw units. Report it. (A real shot+read model, SPEC H-4, is WP4
work; the spike needs only a floor.)

## 3. Exposure normalisation

`ev_i = log2(N_i² / t_i) − log2(ISO_i / 100)` (`rawcheck::ev100`). Relative
radiance:

```
E_i(p) = lin_i(p) · 2^(ev_i − ev_base)
```

So `E_base = lin_base`, the dark wing (ev_base + 2) is ×4, the bright wing
(ev_base − 2) is ×¼. Units: 1.0 = the Base's white point.

**Hypothesis to test (plan v1.2 step 2 wording):** the R5's raw values are
already ISO-gained, so ISO belongs in the exponent as above. Test: on each set,
take the pixels where all three frames are unclipped and uncrushed, and report
`median(log2(E_wing / E_base))` for each wing, in stops. Pass if |Δ| ≤ 0.1 EV.
Sunrise brackets are fixed-ISO (expect: pass trivially, Δ ≈ 0, which only
confirms the shutter term). To test the ISO term the harness also accepts
`--iso-check <raw> <raw>`: two frames of the same scene at different ISO and
compensating shutter (shoot one pair if none exists; a tripod and 10 seconds).
If a varying-ISO pair fails while fixed-ISO passes, the hypothesis is wrong
and ISO must be dropped from the exponent (the sensor data then already
includes it twice). Write the verdict in the report.

## 4. Alignment (translation, MTB, Base is the reference)

Work on a half-resolution luminance: `demosaic_half_with(raw, camera_neutral)`
gives RGB at `(w/2, h/2)`; `Y = 0.2126R + 0.7152G + 0.0722B` computed from
the **exposure-normalised** frames (so the three look alike). Then per wing:

1. Median-threshold bitmaps (Ward 2003): `MTB = Y > median(Y)`,
   `EB = |Y − median| > 4/255 · range` (exclusion band). 6-level pyramid
   (half-res → 1/32 of half-res).
2. Coarse-to-fine: at each level test the 9 shifts `(dx, dy) ∈ {−1,0,1}²`
   around the shift inherited from the level above (×2), score =
   `popcount((MTB_ref XOR shifted MTB_wing) AND EB_ref AND shifted EB_wing)`,
   keep the minimum. Max total shift ±32 px at half res = ±64 px full res.
3. **Full-res shift = 2 × half-res shift**, always even in both axes, so the
   CFA phase is preserved. No sub-pixel, no rotation (SPEC H-3's affine and
   homography are WP4+). Report `(dx, dy)` per wing and the final XOR score as a
   fraction of EB pixels.
4. Apply by index offset when sampling the wing; pixels the shift pulls from
   outside the frame are "missing" for that wing (weight 0).

If any |shift| hits the ±64 cap, say so in the report and still merge.

## 5. Weights, deghost, merge (on the Bayer plane)

For pixel `p` with channel `c`, frame `i`:

```
usable_i = !clipped_hi_i && !crushed_i && !missing_i
hat(x)   = clamp((x − 0.02) / 0.10, 0, 1) · clamp((0.92 − x) / 0.10, 0, 1)    // on lin_i in [0,1]: ramps at both ends
w_i      = usable_i ? hat(lin_i) · 2^(ev_base − ev_i) · (1 − ghost_i) : 0      // 2^(ev_base−ev_i) ∝ exposure H_i: longer exposure, more photons, more weight (noise-optimal in the shot-noise limit)
E(p)     = Σ w_i E_i / Σ w_i
```

Fallbacks when `Σ w_i = 0`:
- all `clipped_hi`: `E = E_darkest` (its clipped value scaled up: the least
  wrong), `flag = ClippedEverywhere`;
- all `crushed`: `E = E_brightest`, `flag = CrushedEverywhere`;
- all `missing` (shift border): `E = E_base`, `flag = Border`.
Report the fraction of pixels with each flag. These are "unrecoverable"
areas; the UI must say so later, never paint detail there.

**Deghost (reference-based, Base wins).** On the half-res normalised `Y`
images, per wing after alignment:

```
d = log2((Y_wing + ε) / (Y_base + ε))                 // ε = 4·σ_read in normalised units
ghost_half = |d| > τ   where both frames are usable at that half-res pixel      // τ = 0.5 stop to start
```

Dilate `ghost_half` by 2 px, box-blur 5×5 → a soft mask in [0,1]; upsample ×2
to the Bayer grid (nearest). `ghost_i` is that value. Report ghost area % per
wing. (SPEC H-5's consensus method and the paintable map are WP4; the spike
only has to show that moving water does not double-print.)

Smoothness: weights vary per pixel and the hat ramps are 10% wide, so no
region seams exist in the spike (there are no regions yet). The blur on the
ghost mask is what keeps the Base-only patches from showing a hard edge.

## 6. Output: a float CFA DNG rawler 0.8 can write and read

Build a `RawImage` from the Base (clone it, then replace):

- `data = RawImageData::Float(E)` with `E` in Base-white units (1.0 = Base
  white; values above 1.0 are the recovered headroom; small negatives from
  noise are kept).
- `blacklevel` = all zeros; `whitelevel` = `[1; cpp]`… **but check**: DNG 1.4
  says BlackLevel/WhiteLevel are not used for floating-point data and the
  nominal range is 0.0–1.0 with values > 1.0 allowed. rawler's writer copies
  `whitelevel` as integers (`WhiteLevel(Vec<u32>)`), so write `1` and confirm
  what RawTherapee/darktable do with it. If they clip at 1.0, scale `E` by
  `1/2^headroom` (headroom = stops gained, from the report) and set
  `BaselineExposure = +headroom` so the file looks the same at default
  rendering; note which path was needed.
- `bps = 32`, `cpp = 1`, same `cfa`, `wb_coeffs`, `color_matrix`,
  `active_area`/`crop_area` as the Base.

Write with the rawler 0.8 API (`src/dng/writer.rs`):

```rust
let mut dng = DngWriter::new(BufWriter::new(File::create(out)?), DNG_VERSION_V1_4)?;
dng.load_base_tags(&merged)?;                // make/model/unique camera, base tags
dng.load_metadata(&base_metadata)?;          // EXIF from the Base (raw_metadata of the Base)
let mut sub = dng.subframe(0);
sub.raw_image(&merged, CropMode::Best, DngCompression::Uncompressed,
              DngPhotometricConversion::Original, 1)?;   // Float → SampleFormat 3, 32 bps (dng_put_raw_uncompressed)
sub.preview(&preview_rgb, 0.9)?;             // the §5 PNG as DynamicImage
sub.finalize()?;
dng.thumbnail(&thumb)?;
dng.close()?;
```

`Uncompressed` is mandatory: `Lossless` **silently converts floats to u16**
(`write_rawimage`, `force_integer`). The file is ~4 bytes × 45 MP ≈ 180 MB;
acceptable for the spike, note it as a WP6 question (DNG 1.4 allows 16-bit
half float and Deflate for float data; rawler does not write either).

Extra EXIF: `DateTimeOriginal` from the Base, `Software = "Storylight"`,
and an `ImageDescription`/XMP note listing the source filenames and the
weights' parameters (τ, margins) so the report can be reproduced from the file.

**Read-back checks** (the plan's acceptance):
1. rawler 0.8 decodes the file (`decode_file`): `data` is `Float`, dims equal
   the Base's, `cpp == 1`, max value > 1.0.
2. Storylight CPU path: after the §0 change (float branch in
   `demosaic_half_with`: normalise `f / white` with white = 1.0 for float
   data, no `as u16`), `slcli` renders it, and the contact sheet / stats pass
   accept it. (The GPU Develop path is not required for WP3; see Q1.)
3. One independent developer: RawTherapee or darktable opens it and shows
   recoverable highlight detail where the camera JPG is blown. Screenshot in
   the report. Lightroom too if JW has it open.

## 7. What the harness measures (`report.json`, one row in `runs.tsv`)

| Field | How |
|---|---|
| per frame: filename, role, ISO, shutter, aperture, `ev100`, scale `2^(ev_i−ev_base)` | from `read_exif`/`ev100` |
| `σ_read` (raw units and stops below white) | §2.1 |
| normalisation Δ per wing (stops, median over mutually usable pixels) and the pass/fail at 0.1 EV; ISO verdict if `--iso-check` ran | §3 |
| MTB shift per wing (full-res px) and residual XOR fraction before/after | §4 |
| ghost area % per wing | §5 |
| flagged pixels %: ClippedEverywhere, CrushedEverywhere, Border | §5 |
| headroom gained: `log2(p99.9(E) / 1.0)` stops above Base white; and shadow gain: `log2(σ_base / σ_merged)` on a dark flat patch (pick the 1% darkest 32×32 block of the Base) | the two numbers that say whether HDR did anything |
| time per stage at full res (decode ×3, normalise, align, weights+merge, DNG write) and peak RSS | `Instant`, `/proc`-equivalent via `sysinfo` or Windows API if cheap; else omit RSS |
| output size, read-back results (rawler / Storylight CPU / external tool) | §6 |

PNGs, all at half res through `demosaic_half_with` + a fixed simple tone curve
(`x^(1/2.2)` after WB and matrix, clip at 1): `base.png`, `merge.png` (the
same curve, so the merge shows *more* only where it has more), `merge-2ev.png`
(exposure −2 EV to show the recovered highlights), `ghost-<wing>.png` (mask
over the Base), `weights.png` (false colour: which frame dominates, SPEC H-6's
contribution view in its crudest form), `camera-jpg-half.png` (the R5's own
HDR JPG downsized to the same size for the A/B), and, if a Lightroom
`-HDR.dng` for the set exists and WP1 made it readable, `lightroom-half.png`.

## 8. Report contents (`docs/design/hdr-merge-spike.md`)

1. The three sets and why they were chosen.
2. The table above for each.
3. Side-by-side crops: merge vs camera JPG vs Lightroom at a blown highlight,
   a deep shadow, a moving element, a tree/sky edge. Say what is better, what
   is worse, in plain words.
4. The hypothesis verdicts: ISO term; float DNG whitelevel handling in each
   reader.
5. Which of alignment / deghosting / float-DNG writing / preview speed is the
   risk for WP4, with the numbers that say so, and what to change in
   hdr-merge.md §5.
6. Time spent per day of the three.

## 9. Order of work (3 days)

Day 1: harness skeleton, roles via `detect`, decode + linearise + normalise,
the Δ check, `base.png`. Day 2: MTB alignment, weights, merge, ghost mask,
`merge.png`, `weights.png`, the DNG write and rawler read-back. Day 3: the
`demosaic_half_with` float branch, external-tool check, the two more sets,
the report. If day 2 slips, drop the ghost mask first (report "unaligned
deghost not attempted"), never the DNG write: whether we can produce a
readable float DNG is the question WP6 hangs on.

## 10. Amendments to hdr-merge-plan.md (apply as v1.3 when wt/hdr lands)

- WP3 step 2: `E_i = lin_i · 2^(ev_i − ev_base)` (sign).
- WP3 step 4 / Accept: "opens in Storylight" = the CPU half-size path after
  the float branch in `demosaic_half_with`; the GPU Develop path is WP6, which
  gains "R32Float mosaic upload and a float branch in `demosaic.wgsl`".
- WP3 step 5: `DngCompression::Uncompressed` is required (Lossless converts
  floats to u16 silently). File ≈ 180 MB; WP6 decides on half-float/Deflate.
- WP2 Accept: add the incremental-scan late-member limit
  (hdr-wp2-clustering.md §2.6).

## 11. Open for JW (recommendations; put into #513)

- **Q1.** Is "opens in Storylight" for the spike satisfied by the CPU
  half-size path (slcli / contact sheet / stats), with the GPU Develop view in
  WP6? Recommendation: yes; the GPU change is a day of its own and proves
  nothing about the merge.
- **Q2.** May the spike shoot one varying-ISO pair for the ISO check (tripod,
  same scene, e.g. ISO 100 1/125 vs ISO 400 1/500)? Recommendation: yes, JW
  shoots it when convenient; until then the report says "ISO term untested,
  Sunrise sets are fixed-ISO".
- **Q3.** Output size: ~180 MB per merge as 32-bit uncompressed. Accept for
  WP3; for WP6 recommend 16-bit half float + Deflate if an independent
  developer reads it (needs a writer extension to rawler or our own).
