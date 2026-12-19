# HDR WP3 — engine spike report

**Status:** 2026-09-12, Storylight Todos 1 (todo #564, continuing #513). Harness
design: @docs/design/hdr-wp3-spike-design.md. Plan: @docs/design/hdr-merge-plan.md
WP3. Code: the engine is `crates/pipeline/src/hdr.rs` (module `storylight_pipeline::hdr`, moved there from the example in WP4 step 0b, #588, no change of behaviour: the DNG and every PNG came out byte-identical), the driver `crates/pipeline/examples/hdr_spike.rs` (decode, roles, renders, report); 4 unit tests in the module
plus the float branch in `demosaic_half_with` (`crates/pipeline/src/lib.rs`, 2 tests).

**The answer in four lines.**
1. The engine is feasible and fast. Three 45 MP R5 raws become an aligned,
   deghosted, weighted merge in **0.2 s** at full resolution (a whole run, decode
   to DNG to read-back, is 7 s; peak memory 1.15 GB), and rawler 0.8 writes a
   **32-bit float CFA DNG that rawler and Storylight's CPU path read back
   exactly**. The float DNG is 179 MB.
2. The merge does what an HDR merge is for where the scene holds still: the sun
   disc the Base clips is resolved (up to 3.2 stops above the Base's white), and
   a dark foreground comes out of the shadows with about 1 stop less noise.
3. The risks for WP4, in order: **(a) deghosting is blind exactly where the
   shadows are** (the Base is crushed there, so nothing can be compared), and a
   moving subject in the dark smears; **(b) the header's exposure maths is only
   good to about ±0.17 stops**, so each wing needs a fitted gain; **(c) no
   independent raw developer has opened the DNG yet** (see §4: JW's
   Lightroom, or a download I may not do on my own).
4. Alignment was the easy part on a tripod (zero shift on all three sets) and has
   one real trap, fixed here (§3).

## 1. The three sets, and why

All in `<photo library>\<collection>\Juniper Picnic 91, 2026`; roles from
`brackets::detect`, never hard-coded. Sets are Base + two wings; **the R5's
"bracket" is not fixed-ISO**: the dark wing is ISO 100, the other two ISO 640.
Chosen from the camera JPGs.

| Set | Raws | Why | Base | Dark wing | Bright wing |
|---|---|---|---|---|---|
| 1 | `_T1A5811..5813` (JPG 5814) | the plan's set; a quiet sky, dark bushes in the foreground | ISO 640 1/2 s f/10 | ISO 100 1/3 s (+3.3 EV) | ISO 640 4 s (−3 EV) |
| 2 | `_T1A5939..5941` (JPG 5942) | **blown highlight**: the sun on the ridge | ISO 640 1/100 f/16 | ISO 100 1/125 (+3.0 EV) | ISO 640 1/13 (−2.9 EV) |
| 3 | `_T1A5959..5961` (JPG 5962) | **motion**: yellow flowers in wind | ISO 640 1/50 f/18 | ISO 100 1/60 (+2.9 EV) | ISO 640 1/6 (−3.1 EV) |

## 2. Exposure normalisation (plan step 2) and the ISO hypothesis

`E_i = lin_i · 2^(ev_i − ev_base)` (a darker frame is scaled **up**; the plan's
sign was reversed, as hdr-wp3-spike-design.md §0 said). `lin = (v − black) /
(white − black)` per frame: the black and white levels **differ by ISO** (ISO 100:
black 511, white 14008; ISO 640: black 2048, white 14888), so they are read per
frame, never taken from the Base.

**ISO belongs in the exponent. Verdict: confirmed.** The Sunrise sets are not
fixed-ISO, so the test the plan wanted JW to shoot a pair for is already in the
data (`--iso-check`, median over every pixel inside both frames' usable range):

| Pair | ISO in the normalisation | ISO left out |
|---|---|---|
| 5811 (ISO 640) vs 5812 (ISO 100) | +0.168 stops | −2.510 |
| 5939 vs 5940 | −0.104 | −2.782 |
| 5959 vs 5960 | −0.164 | −2.842 |
| 5811 vs 5813 (both ISO 640, the control) | +0.059 (pass) | +0.059 |

Without the ISO term the frames are 2.5–2.8 stops apart (the ISO ratio is 2.68
stops); with it they are within 0.17. So the R5's raw values are ISO-gained and
ISO is counted once. **JW's varying-ISO pair is not needed**: Q2 in the design is
answered by this data.

**But the 0.1-stop target is missed on the ISO-100 wing (0.10–0.17), and the
sign changes from set to set.** The fixed-ISO control passes (0.06). So the header
says ISO 640 vs 100 and the sensor disagrees by an amount that is not a constant:
nominal ISO is not an exact gain (or the light moved between frames; sunrise).
A per-wing fit (gain and offset through the per-brightness medians of the
aligned pixels, `radiometric_fit`) describes the data to an rms of 0.0005–0.0017
of the Base's white:

| Wing | fitted gain (stops) | fitted offset (Base raw counts) | bins | rms |
|---|---|---|---|---|
| set 1 ISO-100 | +0.152 | +38.6 | 24 | 0.0013 |
| set 1 4 s | +0.013 | +22.9 | 11 | 0.0017 |
| set 2 ISO-100 | −0.116 | +31.2 | 24 | 0.0005 |
| set 2 1/13 | +0.068 | +7.0 | 11 | 0.0016 |
| set 3 ISO-100 | −0.174 | +16.6 | 24 | 0.0014 |
| set 3 1/6 | −4.1 (**rejected**) | +740 | 17 | 0.0205 |

The set-3 bright wing is a failed fit (the flowers moved; the harness keeps the
header's numbers when gain is outside 0.7–1.4, offset over 0.02 or rms over
0.005). **The offsets are real but must not be applied**: they come from the
mid-tones, and extrapolated to the deep shadows they crush them to black (seen
on set 1 with both offsets applied: the foreground went black at +3 EV). `--calibrate` applies the gain
only; it moves the recovered headroom by 0.1–0.2 stops and nothing else
visible. **Recommendation for WP4: fit the gain per wing from the aligned data
and use it; measure the black level, do not fit it** (the R5's CR3 gives rawler no
optical-black areas, so `σ_read` here is the 1%-darkest-pixel fallback:
1.8–2.0 raw units; a real black measurement is open work).

## 3. Alignment (plan step 3)

Median-threshold bitmaps, 6 levels on a half-resolution luminance of the
exposure-normalised frames, translation only, Base as reference, full-res shift =
2 × half-res shift (so the CFA phase is kept). **All six wings aligned to
(0, 0)** — the Sunrise shots are on a tripod — with a residual XOR of 0 to
0.0086 of the compared pixels (the larger two are set 3, where leaves moved).
Cost: 0.07–0.12 s for both wings including the pyramids.

**The one real finding: on a sky, MTB scores tie.** A smooth gradient has the
same bitmap at almost any shift, so every candidate scores 0 and the first one
tried won: the first run aligned both wings to the ±64 px cap, ghosted 12–14% of
the frame and made a broken merge. Fix (in the code, with a unit test): among
candidates within 0.02% of the best score, take the shortest shift.
Consequence for WP4: translation-only MTB is trustworthy only with texture; the
screen should show the per-wing shift and the residual and let a user override
it, and the plan's "no sub-pixel, no rotation" is fine for a tripod and untested
for hand-held brackets (none exist in this folder).

## 4. The float DNG (plan step 5), and who opens it

`rawler` 0.8's `DngWriter` writes a float CFA DNG: `RawImageData::Float`,
`DngCompression::Uncompressed` (mandatory; Lossless converts to u16), bps 32,
`SampleFormat` IEEE float, black 0, white 1, Base's CFA, white balance, colour
matrices and EXIF carried over, a 1024 px JPEG preview and a thumbnail. It is
named `<Base stem>-SL-HDR.dng` and the spike writes it to a scratch folder
outside any collection. 179–179.3 MB, 0.3 s to write.

- **rawler reads its own file back**: `Float`, 8192×5464, `cpp` 1, black 0,
  white 1, max value 1.03 / 9.41 / 1.38 for sets 1/2/3 (so values above 1.0, the
  recovered highlights, survive; rawler does not clip at the white level).
- **Storylight, CPU path: yes.** After the float branch in `demosaic_half_with`
  (it truncated floats to `u16` and applied the highlight reconstruction, which
  treats anything over 1.0 as a clipped sensor value; both are fixed, with two
  tests that failed first), the DNG renders through the same function slcli uses
  and the result equals the in-memory merge (`readback.png` vs `merge.png`: mean
  difference 0.001 of 255, maximum 4). The library's scan fingerprints it
  (thumbnail from the embedded preview, 70 ms) and detects no bracket in it.
  The GPU Develop path (R16Uint upload) still reads a float raw as zeros: WP6.
- **Found writing it:** `SubFrameWriter::preview` writes into the sub-IFD it is
  called on; called on the raw's it overwrites the raw's width, sample format and
  samples-per-pixel with the preview's, and rawler then **panics reading its own
  file**. The preview must be its own `subframe(1)` (what dnglab does).
- **Not done: an independent raw developer.** Neither RawTherapee nor darktable
  is installed, and installing one is a download I did not make without being
  asked. Lightroom Classic and ON1 are installed; opening the file in either
  needs JW (importing it into his Lightroom catalog changes his catalog). **The
  question for JW is one line: open
  `%USERPROFILE%\storylight-wt\_pictures\hdr-compare\_T1A5939-SL-HDR.dng` (the sun
  set; the spike's scratch folder `…\spike\set2\` is gone, this is where it lives
  now) in Lightroom, and tell me
  whether the sun and the cloud edge have detail at −2 EV.** Whether readers clip
  at white level 1 (the plan's `BaselineExposure` fallback) is therefore still
  unknown; the file is written without it. Until that is answered the report
  cannot say the DNG is portable.

## 5. What the merge looks like (plan step 6)

Crops, left to right (committed beside this file):
`hdr-merge-spike/sun-base-merge-camera.jpg` (set 2: Base and merge at −2 EV, the
camera's JPG), `hdr-merge-spike/shadows-base-merge-mergecal.jpg` (set 1, +3 EV:
Base, merge, merge with the fitted gain), `hdr-merge-spike/wind-base-merge-camera-ghost.jpg`
(set 3: Base, merge, the camera's JPG, the bright wing's ghost mask).

Same 3 sets, `renders` in the scratch folder. A linear radiance merge looks
like the Base by construction; the difference shows when both go through the
same tone curve (`base-tm+3.png` / `merge-tm+3.png`: +3 EV, Reinhard shoulder).

- **Blown highlight (set 2, the sun): clearly better than the Base.** At −2 EV
  the Base shows a flat clipped disc with a yellow-green halo and a yellow cloud
  edge; the merge resolves the disc (orange, with structure) and shrinks the
  halo. 4,843 sampled Base-clipped pixels recovered; the merge's brightest
  0.01% is 2.4 stops above the Base's white (max 9.4× white). A yellow fringe
  remains on the cloud edge in the −2 EV render; I believe that is the preview
  curve clipping each channel above 1.0, not the merge, but I have not shown it.
  The camera's own JPG keeps a bright, flat disc and a similar halo.
- **Deep shadow (set 1, foreground bushes): better in noise, worse in sharpness.**
  σ over the darkest 1% 32×32 block: Base 0.00029, merged 0.00014 — **1.06
  stops less noise**. But the bright wing is a 4 s exposure of wind-moved leaves,
  and the merged shadows are visibly smeared (hazy, soft) next to the Base. The
  ghost test flagged only 1.7% of that wing, because it cannot judge motion where
  the Base is crushed.
- **Moving element (set 3, flowers): the spike's rule beats the camera.** The
  camera's JPG is smeared across the whole flower bed; the merge stays as sharp
  as the Base because 28% (bright wing) and 12% (dark wing) of the frame fell
  back to "Base wins". The cost is the shadow gain: 0.17 stops instead of the
  1 stop of set 1. One small purple speck appears at a flower edge in the merge
  (a few pixels where CFA sites of one pixel pulled from different frames).
- **Tree/sky edge:** no seam visible at the ridge in sets 1 and 2 at 100%; the
  per-pixel weights vary smoothly and there are no regions yet.
- **Camera JPG:** a tone-mapped picture, not comparable with a radiance merge
  without a tone-mapper; it shows what the user will expect to *see*: lifted
  shadows and a glowing sun. Everything above says the merge holds the data to
  make that picture without the camera's smear; the tone-mapper is WP5/WP6 work.

## 6. The numbers

Per frame, all frames: `report.json` and `runs.tsv` in each output folder.

| | set 1 | set 2 | set 3 |
|---|---|---|---|
| ghost area, dark / bright wing | 0.4% / 1.7% | 1.6% / 15.4% | 11.9% / 28.3% |
| flagged pixels: clipped everywhere / crushed everywhere / other | 0 / 0.04% / 0.06% | 0.006% / 0 / 0.27% | 0 / 0 / 0.04% |
| headroom, median over Base-clipped pixels | none clipped | +0.59 stops | +0.11 stops |
| shadow noise gain | 1.06 stops | 0.23 | 0.17 |

Time per stage, full resolution, 8192×5464, three frames (sets agree within 5%):

| decode ×3 | half-res luma | pyramids | align ×2 | fit ×2 | ghost ×2 | **weights + merge** | write DNG | read back |
|---|---|---|---|---|---|---|---|---|
| 1.5 s | 0.03 s | 0.08 s | 0.08 s | 0.03 s | 0.3 s | **0.2 s** | 0.3 s | 0.03 s |

(The PNG renders add 0.5 s each and are the spike's, not the engine's.) Peak
working set of a whole run: **1,151 MB** (set 2). No GPU is used anywhere.

## 7. Recommendation for WP4 (what to change in hdr-merge.md §5)

1. **Preview speed is not a risk.** A full-resolution merge is 0.2 s on CPU;
   the Draft budget (<300 ms at ¼ res) is met by 20×. Drop any plan for a GPU
   merge path; the cost is the float *display* (WP6), not the merge.
2. **Deghosting is the risk, and it is a design problem, not a tuning one.**
   "Base wins" works where the Base is exposed, and does nothing where it is not:
   the shadows are where moving foliage smears (set 1) and where the rule discards
   the bright wing wholesale when it does fire (set 3). WP4's per-region
   Include/Exclude and "Use Base only" are the right answer; the engine should
   also compare the two wings with each other where both are usable (the
   brighter pair), which this spike did not do, and the Problems overlay should
   mark "motion judged from one frame only" in the shadows.
3. **Exposure normalisation needs a per-wing fit of gain**, from the aligned data
   (0.03 s). The header is good to ±0.17 stops, not 0.1. Do not fit or apply a
   black offset; measure it (needs optical-black areas rawler does not return for
   the R5's CR3, or a dark-frame step).
4. **Alignment:** keep MTB translation, with the tie-break; show shift and
   residual; plan an affine fallback only if a hand-held bracket ever shows up.
5. **Float DNG writing works but is unproven in a second reader.** Keep
   uncompressed 32-bit for WP4; 179 MB per merge. Decide half-float/Deflate only
   after the Lightroom answer (§4). The preview must be a separate sub-IFD.
6. **Highlights beyond 1.0 need the display work in WP6** (a scene-referred
   curve; `render` here clips per channel and shows an orange sun).

## 8. Not done, and time

- The independent reader (§4); Lightroom if JW opens it.
- The 0.1 EV normalisation target is missed on three of three ISO-100 wings
  (the fix above is a fit, not a better formula).
- No hand-held bracket exists in the folder, so alignment beyond zero shift is
  tested only on a synthetic image (a 5, −3 px shift is recovered; unit test).
- Peak memory was measured by polling the process, once.
- Time: the harness, the float branch and all three sets were built and run in
  one working session, well inside the 3-day box; the box's remaining days were
  not used, and nothing was cut from the design except the independent reader and
  `lightroom-half.png` (no Lightroom merge of these sets existed then; one does
  now, §9).

## 9. Against Lightroom (TODO #577, 2026-09-13)

JW merged set 2 in Lightroom Classic 15.6 (Photo Merge > HDR, Adobe Standard) and
asked how ours compares: "I'm not convinced what LR does is the best we can do.
But it's at least quite good." So Lightroom is a **reference to measure against,
not the target**. Everything here is measured by
`crates/pipeline/examples/hdr_vs_lr.rs` (reads both DNGs and the three raws, writes
nothing but the crops; 5 s). Its last output is kept as
`_pictures\hdr-compare\vs-lightroom\` in the worktree root. Inputs:
`_T1A5939-SL-HDR.dng` (ours, 179,218,802 bytes, regenerated by `hdr_spike` into
`%USERPROFILE%\storylight-wt\_pictures\hdr-compare\`; §4's `…\spike\set2\` path no
longer exists) and `<photo library>\<collection>\_T1A5939-HDR.dng`
(Lightroom's, 21.4 MB, read only).

**The two files.**

| | ours | Lightroom's |
|---|---|---|
| layout | CFA (the Base's mosaic) | LinearRaw, 3 samples a pixel (demosaiced) |
| samples | 32-bit float, uncompressed | 16-bit half float, JPEG XL lossy (Compression 52546, `JXLDistance` 0.5, effort 7), 416×400 tiles, 280 of them |
| size | 179 MB | 21.4 MB |
| white / black | 1 / 0; the Base's white is 1, the headroom goes up to 9.41 | 32768 / 0; the Base's white is 3,343 of it (0.10), so the headroom reaches 9.8 |
| BaselineExposure | none written | +3.56 |
| colour | the Base's white balance, matrices | `AsShotNeutral` 0.554, 1, 0.501, two `ColorMatrix` and `ForwardMatrix`, Adobe Standard profile tables |
| extras | 1024 px preview and thumbnail | 8 sub-IFDs: reduced LinearRaw (2048, 512, 256 px), previews, 8-bit masks |
| read by | rawler and Storylight's CPU path | Lightroom; rawler cannot (`Unsupported compression method: JPEGXL, storage: Tiles`); Storylight can with the recipe on `wt/jxlspike` (jxl-oxide with wide buffers, linear sRGB requested, the sRGB-to-Rec.2020 matrix undone; all 280 tiles, 1.2–1.8 s) |

Same 8192×5464 frame and no crop on either (`DefaultCropSize` is the full frame).
Lightroom's picture sits one half-resolution pixel (two full-resolution pixels)
from ours; that shift is taken out below.

**Measured, and how.** Both brought to half resolution (a 2×2 quad, camera RGB, no
white balance) and compared pixel for pixel; ours has the Base's white at 1.
Lightroom's gain to ours is found on mid-range pixels (ours 0.05–0.4 of white):
G 3,343 (R 3,308, B 3,303: R/G and B/G 0.989 and 0.988, so Lightroom applied no white
balance and keeps the camera's channels, within 1%).

1. **The transfer is linear.** Lightroom divided by ours (after that gain), per
   channel, by level of ours: within ±1% from −8 to −5 stops, within ±3% from −3
   to 0, 0.95 at −4..−3 (84,000 pixels), and 1.05–1.07 above the Base's white
   (about 6,000 pixels there). Neither applies a curve to the merged radiance.
2. **Highlights: the same.** Over the 8,808 half-resolution pixels the Base
   clips: both end at the clip of the darkest frame (ours 9.4× the Base's white,
   Lightroom's 9.8×, which is its `WhiteLevel`; **6.6% and 6.4% of those pixels sit
   at the ceiling, clipped in every frame**: the sun's core, which neither recovers,
   and both render pink). Below the ceiling: median +0.52 stops (ours) against
   +0.59 (Lightroom), p90 +2.32 against +2.38, p99 +2.99 against +3.08: Lightroom
   0.06–0.09 stops higher, which is the size of the gain's own uncertainty.
3. **Gain per input frame: the same.** The gain each merge implies for the
   ISO 100 1/125 wing (`_T1A5940`): ours +3.079 stops against the Base's, Lightroom
   +3.057; the 1/13 s wing (`_T1A5941`): −2.941 against −2.930. **Within 0.022 stop.**
   Our fitted gain (the per-wing fit of §2) is as good as Lightroom's; the header's
   ±0.17 stop error (§7.3) is not in either.
4. **Luminance noise: the same.** In the darkest 1% of 32×32 blocks (107 blocks, a
   mean of 0.0017 of the Base's white, 9.2 stops down) σ is 0.21 of the mean in ours,
   0.195 in Lightroom's (−0.11 stop). **Colour noise: Lightroom's is half** (σ of
   log₂ R/G and B/G, same blocks: ours 0.311 and 0.313 stops, Lightroom 0.144 and
   0.148); in the crop below ours is speckled with red and green dots and
   Lightroom's is smooth. Caveat: Lightroom's file is lossy JPEG XL, and that codec
   quantises colour harder than brightness, so some of the smoothness is the codec's;
   a lossless export would separate the two, and none exists.
5. **They differ most in the moving foliage and at bright edges.** 9.5% of the
   pixels (where ours is over 0.002 of white) differ by more than 0.5 stop, 2.6% by
   more than 1 stop; sky, cloud body and the sun's rays agree, the foreground bushes
   and the ridge line do not (`against-lr-disagreement-map.jpg`; red = Lightroom
   brighter).
   - **Foliage.** In the lower 40% of the frame, on pixels where the Base is
     0.05–0.6, the correlation of the fine detail with each input: ours 1.000 with the
     Base (it *is* the Base there: the weights are exposure-led), 0.14 with the
     ISO 100 wing, 0.55 with the 1/13 s wing for the Base itself; Lightroom −0.07 with
     the Base, 0.29 with the ISO 100 wing and 0.08 with the 1/13 s wing. Lightroom
     takes the detail of the leaves from the lower-noise ISO 100 frame and
     lets the Base go, even where the Base is well exposed; the leaves moved (the 1/13 s
     wing's ghost mask flags the whole foreground bush), and in the crop
     (`against-lr-foliage-0ev-…`) ours has crisp leaves and Lightroom's are soft and
     doubled. Lightroom's choice is an SNR-weighted merge; ours takes the best
     exposed frame. **Where leaves move, ours is better; where they don't, Lightroom's
     is quieter.**
   - **The cloud rim by the sun.** At 0 and −2 EV ours has a clipped, yellow-white
     rim along the cloud edge and a yellow-green fringe (0.22% of the 4,601 bright
     fast-changing pixels there are greener than G/R 0.8; Lightroom 0.00%);
     Lightroom's rim keeps its detail and is orange (`against-lr-sun-…`). Both go
     through one render path, so this is the data. §5's guess that it was the preview
     curve clipping is wrong. The ISO 100 wing's ghost mask outlines every high
     contrast edge (cloud rim, ridge, ray edges) two or three pixels wide
     (`against-lr-ghost-mask-bright-wing-sun.png`; the mask is the 1.6% of §6). I
     read the blown rim as that outline sending the rim back to the clipped Base
     (the test reads a small misalignment, or flare that differs between exposures,
     as motion); I have not shown it by changing the test.

Crops (ours left, Lightroom right, same render path: white balance, the camera
matrix, exposure, one shoulder): `against-lr-sun-minus2ev-…`, `against-lr-sun-0ev-…`,
`against-lr-dark-foreground-plus3ev-…`, `against-lr-foliage-0ev-…`, in
`hdr-merge-spike/`.

**What WP4 should change, and what it should not copy.**

1. **Make the ghost test tolerate edges.** Compare after allowing a one-pixel
   shift (or on a small blur), and open the mask (erode, then dilate) so a two-pixel
   outline is not motion; never let "the Base wins" take a pixel the Base clips
   unless a second frame also shows motion there. This is the cloud rim and the
   green-yellow fringe, the one place Lightroom is clearly better on an ordinary
   scene.
2. **Add colour-noise control to the merged shadows** (a chroma-only smoothing, or
   weighting the ISO 100 frames in by their noise). Measure first against the
   lossless case: part of Lightroom's advantage is its codec.
3. **Keep the per-wing gain fit** (§7.3): it matches Lightroom's within 0.022 stop.
4. **Keep "the best exposed frame wins" for moving content**, and do not copy
   Lightroom's soft, doubled foliage; weighting by noise (item 2) should be applied
   only where the frames agree.
5. **Copy how the file is scaled**: Lightroom's values end at its `WhiteLevel`
   (the merge's own ceiling) with `BaselineExposure` +3.56 so a reader that clips at
   the white level still opens it at about the Base's brightness (+3.56 against the
   3.29 stops the Base's white sits below the ceiling). Ours has the Base's white at 1 with the
   headroom above it and no `BaselineExposure`; a reader that clips at 1 (§4: still
   untested) would lose exactly the highlights the merge recovered. Scale to the
   ceiling and write the exposure offset.
6. **Do not decide the file format from Lightroom's.** Lightroom's 21 MB is lossy
   (JPEG XL distance 0.5) and demosaiced; ours is 179 MB, lossless and still a
   mosaic. Half-float with Deflate or lossless JPEG XL (§7.5) is open, and rawler
   cannot write or read either yet.

Not measured: Lightroom's own HDR display and export (a separate path, out of
scope), a second set (only set 2 has a Lightroom merge), and anything on JW's
screen.

## 10. WP4 engine changes, measured (#588)

Each change of docs/design/hdr-merge-plan.md WP4 (E1-E6) is run on set 2 of
Juniper Picnic 91 (`_T1A5939/40/41.CR3`) with the section 9 harness, before and
after, and the numbers go in this table. Commands (release; outputs under
`%USERPROFILE%\storylight-wt\_pictures\hdr-wp4\<step>\`, outside any collection):

```text
hdr_spike <out>/ours <S>\_T1A5939.CR3 <S>\_T1A5940.CR3 <S>\_T1A5941.CR3
hdr_vs_lr --ours <out>/ours/_T1A5939-SL-HDR.dng --lr <S>\_T1A5939-HDR.dng --out <out>/vs <the three CR3>
```

The rows are the harness's own lines: section 9's items 3, 4, 4b, 5 and 6.

| step | clipped px: p50 / ceiling share | colour noise R/G, B/G (stops) | foliage detail vs Base | gain wing 1 / wing 2 vs LR (stops) | px differing > 0.5 / > 1 stop | cloud rim: G/R > 0.8 | time |
|---|---|---|---|---|---|---|---|
| E0 baseline (main 0aaf79f, run 2026-09-13) | +0.52 / 6.6% | 0.311 / 0.313 (LR 0.144 / 0.148) | 1.01x (LR 0.46x) | -0.022 / +0.011 | 9.51% / 2.63% | 0.22% (LR 0.00%) | merge 10.7 s end to end |
| E1a edge-tolerant ghost mask (3x3 tolerance, opened) | +0.52 / 6.6% | 0.261 / 0.275 | 1.01x | -0.022 / +0.011 | 3.91% / 1.65% | 0.22% | same |
| E1b a clipped Base is not overruled by one wing's mask | unchanged | unchanged | unchanged | unchanged | unchanged (DNG byte-identical to E1a) | 0.22% | same |
| E2 leave out pixels next to a clipped photosite (3x3 max, 0.80 to 0.96) | +0.52 / 6.6% | 0.261 / 0.275 | 1.01x | **-0.005** / +0.011 | 3.91% / 1.65% | **0.04%** (LR 0.00%) | merge stages 4.7 s (4.5 before) |
| E3 colour noise: measured, no change (see below) | | | | | | | |
| E5 scale to the ceiling, write BaselineExposure +3.234 | unchanged | unchanged | unchanged | unchanged | unchanged | 0.04% | merge and write stages unchanged (the early stages' wall times that run were 3x slower: the machine was busy with other builds) |

E0 reproduces section 9 to the digit, so the harness and the inputs are the
same as when section 9 was written.

**0b, the engine move (no change of behaviour).** The spike's engine (the alignment,
the radiometric fit, the ghost mask, the merge, the DNG writer) now lives in
`crates/pipeline/src/hdr.rs`: arrays and frame metadata in (`Src`: name, raw plane, ev100,
black, white), the merged plane (`Run`, `merge_set`) and the DNG (`write_dng`) out, no catalog
types, so the WP4 merge task and the harness call the same functions. The example keeps
what is not engine: reading headers, bracket roles, the renders and the report.
Run again on set 2 after the move: `_T1A5939-SL-HDR.dng`, `base.png`, `merge.png`,
`weights.png`, both ghost overlays, `merge-tm+3.png`, `readback.png` byte-identical to E0,
`report.json` equal apart from timings and the path.

Also read from `report.json` (ghost masks, share of compared pixels, wing 1 = the ISO 100
frame, wing 2 = the 1/13 s frame) and the flags (the Base's value used where a wing was
masked, "other"):

| step | ghost area wing 1 / wing 2 | flagged "other" | foliage correlation with the Base / wing 1 / wing 2 |
|---|---|---|---|
| E0 | 1.55% / 15.37% | 0.270% | 1.000 / 0.140 / 0.547 |
| E1a | 0.46% / 6.62% | 0.028% | 1.000 / 0.140 / 0.547 |

**E1a reading.** The mask drops to under a third (the cloud rim, ridge and ray edges are
no longer outlined) and the pixels that disagree with Lightroom by more than half a stop
fall from 9.51% to 3.91% (more than a stop: 2.63% to 1.65%), with the foliage still the
Base's (the correlations do not move: the bush that moved is still masked, as whole areas).
Colour noise falls from 0.311 / 0.313 to 0.261 / 0.275 stops because the ISO 100 frame
now contributes where it used to be masked at edges. The cloud rim's green-yellow fringe
(G/R above 0.8, 0.22%) did not move: it is not the ghost mask's (E1b and E2 are next).
A feature narrower than five half-resolution pixels (ten full-resolution) is no longer
a ghost; the foliage numbers are the check that this costs nothing visible on this set.

**E1b reading.** On set 2 the rule changes nothing (the DNG is byte-identical to E1a's):
after E1a no pixel is left where the Base is clipped and exactly one wing is masked. On five
other Juniper Picnic 91 brackets (`_T1A5811`, `5815`, `5823`, `5831`, `5835`, each with and
without the rule): four come out byte-identical, and `5835` changes 664 of 11.2 million
half-resolution pixels (0.006%, a band along y 725-832) with the "Base value used" flag
going from 0.0025% to 0.0001%. So the rule is correct, small, and costs nothing; it is kept.
Outputs: `_pictures\hdr-wp4\e1b-sets\{with,without}`.

**E2 reading.** The weight of a pixel falls to nothing as the brightest photosite within one
pixel of it (the plane's 3x3, all colours) nears the clip (1 up to 0.80 of the range, 0 from
0.96, a smoothstep between). The green-yellow fringe along the cloud rim by the sun, which
neither the ghost mask nor E1b touched, goes from 0.22% of those 4,601 pixels above G/R 0.8
to 0.04% (Lightroom 0.00%); the ISO 100 wing's implied gain against Lightroom's closes from
-0.022 to -0.005 stops; nothing else in the table moves, and the cost is a 3x3 maximum per
frame per pixel inside the merge (stage time 4.5 s to 4.7 s). Measured one change at a
time: E1a, then E1b, then this, each on the build that had only the changes before it.

**E3, measured, no engine change.** The harness now also prints the colour noise of each
input frame over the same darkest blocks (a ratio of channels needs no gain), and an
`engine id` at the top: FNV-1a of `src/hdr.rs` at build time, which `hdr_spike` also writes
into `report.json` and `hdrstep`-style runs compare with the file on disk (a stale build
shows as a different id; added after a stale binary gave E2 the numbers of E1).

| in the 107 darkest 32x32 blocks, sigma of log2 R/G, B/G (stops) | |
|---|---|
| `_T1A5939` (the Base, 1/125) | 0.905 / 0.892 |
| `_T1A5940` (ISO 100 wing) | 0.887 / 0.876 |
| `_T1A5941` (1/13 s wing, the longest) | 0.275 / 0.285 |
| **ours** | **0.261 / 0.275** |
| Lightroom (lossy JPEG XL, distance 0.5) | 0.145 / 0.148 |

The merge already is the best frame it was made from, a little better (0.261 against 0.275):
the weights follow exposure time, which is the noise-optimal weighting, and the
1/13 s frame carries the shadows. The other two frames are three times noisier there and
cannot lower the figure. So "weight the low-noise frames in where the frames agree" is
what it does; what separates it from Lightroom (a factor of 1.8) is something done to the
colour after the merge (a denoise in Lightroom's merge, or its codec: its file is lossy and
quantises colour harder than brightness; no lossless export exists to tell the two apart).
A chroma-only smoothing in the merge would bake a processing step into the raw master and
blur real colour edges on a mosaic; Develop's own noise reduction (Luminance / Color, docs/app.md, docs/architecture/pipeline.md)
is the place, on the merged file like any other. **Recommendation: no change to the merge
for E3; the gap is not a merge defect.** If JW wants it closed in the merge anyway, the
cheap form is a chroma-only median on the demosaiced half-size view, which is a Develop
feature, not a WP4 engine one.

**The end-to-end check for E3 stays open until WP6** (Tech Lead's ruling on E3, relayed
2026-09-13: not a merge defect, no chroma smoothing in the merge; a merged raw is a master and
denoise is an edit). "Left to Develop's colour noise reduction" holds only once Develop can
open the float DNG: today the GPU path reads a float raw as zeros (WP6). So the check that
closes E3 is the merged DNG in Develop with colour NR at its default, exported, compared with
Lightroom's export (JW, item 142: the export is the deliverable). Not done; waits for WP6.

**E5 reading.** The file is written divided by the merge's ceiling (`hdr::ceiling`: the
larger of the darkest frame at its clip, 8.0 here, and the data's own maximum, 9.41: a pixel
clipped in every frame takes the darkest frame's raw value, which the sensor carries past the
declared white; the first version used the scale alone and the read-back maximum was 1.18,
caught by the check below) and carries `BaselineExposure` +3.234 (`log2` of it, in thousandths,
tag 50730 as a signed rational). Lightroom's is +3.56 (the 3.29 stops its ceiling is above
the Base's white, and 0.27 of its own). Checks: the read-back DNG's maximum is exactly 1.0,
its white level 1, `BaselineExposure` read back from the file; and with the harness adding
the exposure back (a reader that applies the tag), every figure above is the same as before
the scaling, to the digit (clipped p50, noise, foliage, gains, disagreement, cloud rim). A
reader that clips at the white level now loses nothing; one that ignores the tag shows the
picture 3.2 stops dark, as it would Lightroom's. **Storylight's own readers do not apply
`BaselineExposure` yet** (rawler 0.8 does not put it in `RawImage`; the CPU half-size path
and the thumbnails of a merged DNG would be dark): that belongs to WP6 with the Develop path,
and is the reason a merged DNG must not be offered to the library before it. Format (half
float with lossless compression, or lossless JPEG XL) is WP6's measurement, unchanged:
this file is still 179 MB uncompressed 32-bit float.

### E6, hand-held alignment: measured on Estatoe Falls (2026-08-23, 11 brackets, #585)

All ten three-frame brackets of `<photo library>6\Estatoe Falls with Meadow Wardens`
(`_T1A9023` to `_T1A9064`; `_T1A9018-21` is four frames and the bracket detector refuses it
as one set) were merged with `hdr_spike` as it stood after E5, then again with the shift
window raised. Per wing: the whole-frame shift in full-resolution pixels, and the share of
bitmap pixels that still disagree at that shift (`xor`: at no shift to at the shift, the
merge's own alignment score; 0.000-0.001 on every tripod set), and the share of compared
pixels the ghost test then masks.

| set (first frame) | wing 1 shift | xor no shift to shift | ghost | wing 2 shift | xor | ghost | what it is |
|---|---|---|---|---|---|---|---|
| 9034 | 0, 0 | 0.000 / 0.000 | 0.2% | 0, 0 | 0.000 / 0.000 | 0.1% | still (Lightroom's merge exists: 0.19% of pixels differ by more than half a stop, section 9's harness) |
| 9030 | 2, 0 | 0.005 to 0.001 | 0.7% | 6, 0 | 0.038 to 0.006 | 1.8% | hand-held, translation fixes it |
| 9042 | -4, -20 | 0.062 to 0.005 | 0.7% | -10, -56 | 0.100 to 0.016 | 16.4% | hand-held, translation fixes it; water |
| 9050 | 10, 34 | 0.040 to 0.006 | 6.3% | 8, 22 | 0.029 to 0.007 | 9.1% | hand-held, translation fixes it |
| 9054 | 2, **-78** (was -64, capped) | 0.014 to 0.003 | 24.6% | 42, **-88** (was -64) | 0.050 to 0.016 (was 0.022 at the cap) | 24.9% | hand-held, **capped before**; blur at the left of the frame |
| 9023 | **-90** (was -64, capped) | 0.091 to 0.081 | 23.6% | 0, 0 | 0.064 to 0.064 | 26.1% | camera moving during the exposure (blurred sides) |
| 9038 | -126, -50 (was -64) | 0.188 to 0.173 | 46.3% | -124, -34 | 0.127 to 0.117 | 35.5% | **intentional camera movement**: every frame a different smear; not a bracket to merge |
| 9046 | 0, 10 | 0.056 to 0.053 | 15.7% | 0, 8 | 0.053 to 0.047 | 19.9% | hand-held, sharp; the shift does not help: foreground and water |
| 9058 | 0, -2 | 0.018 to 0.017 | 1.0% | 0, -2 | 0.031 to 0.030 | 9.6% | hand-held, big rock close to the lens |
| 9062 | -4, -2 | 0.034 to 0.021 | 0.6% | -4, -4 | 0.050 to 0.030 | 2.4% | hand-held, big rock close to the lens |

**What the numbers say.** (1) One shift of the whole frame is enough where the scene is far
away: sets 9030, 9042 and 9050 fall to 0.001-0.016 after it, 4 to 56 px of shift, no rotation
visible in the score. (2) **The window was too small**: 9054, 9023 and 9038 asked for 78, 88,
90, 124 and 126 pixels and were clamped to 64 (`capped`), and 9054's second wing reads
0.022 at the cap and 0.016 free. The window is now 64 half-resolution pixels (128 at full
resolution; the pyramid reaches 63); the change is the constant `MAX_SHIFT_HALF` and a test
(a 50 px shift on a 1024 px noise image: found, not clamped; red at 32). (3) What is left,
0.017-0.05 on 9046, 9058 and 9062 (hand-held, a big rock or the stream in the near
foreground), is either parallax or rotation that a single shift cannot take out, or the
scene moving (water, leaves); the numbers cannot tell which. A block-by-block residual
search was tried on top (each 128 px block aligned on its own with `align_luma`) and does not
separate them: on the tripod set it reports the same 2 px median residual, the bitmaps of
frames three stops apart disagree at that scale from noise, so it was not kept. (4) 9038 is
not a merge case at all (the camera swept during all three frames), and 9023, whose sides are blurred the same way, is close to it.

**Recommendation for E6, not a port yet.** Keep the one-shift alignment with the larger
window: it is right for the far-scene hand-held sets and the cost is a constant. Whether
LightCraft's feature fit, per-block refinement and one resample would take the remaining
0.02-0.05 down needs a reference we do not have for a hand-held set: Lightroom's merge of
`_T1A9042` and of `_T1A9058` (hand-held, the first with water, the second with a rock
close to the lens; both Auto Align on, Deghost default, saved next to the originals) would
give the harness the same comparison section 9 makes on a tripod set (the ghost areas and the
foreground detail against what JW actually gets). Until then the numbers do not show a
residual misalignment that the ghost test does not already contain (its masks, 0.6-25%,
send those pixels to the Base). Ask JW for those two merges (through the Code Reviewer).
Memory: the merge stays on the Bayer plane (3 frames of 45 MP, 4.6 s of merge stages here),
unlike LightCraft's after-demosaic ~4 GB.

## 11. WP4 4c, the segmentation measured first (#588; probe: `crates/pipeline/examples/hdr_seg.rs`)

Question: can the Eligibility tab's mosaic (hdr-merge-plan.md 4c: one segmentation shared by all
exposures, tiles grouped into 5-20 regions by equal eligibility) be made from a superpixel
segmentation, at what cost, and is it stable enough to keep? The probe runs the engine on a
bracket, takes the merged picture at a working size of about 1/16 of the frame (512 x 341 for a
45 MP raw; a working pixel is 8 half-resolution pixels), segments it with SLIC superpixels on
(log luminance, log R/G, log B/G, position), gives every tile an eligibility per exposure (usable
where under 20% of it is clipped, under 20% crushed and, for a wing, under 25% moved by the engine's ghost
mask; these three numbers are the probe's own picks), groups touching tiles of equal eligibility into
regions and absorbs regions under 0.25% of the picture into the neighbour they share the longest border
with. Edge recall is the share of the picture's strongest edges (top 6% of gradient) that lie within one
working pixel of a tile border, against a plain grid of the same number of tiles.

| set (frames) | tiles | edge recall: tiles / grid | distinct eligibility patterns | regions raw to absorbed | regions over 1% | largest region |
|---|---|---|---|---|---|---|
| Sunrise Jul 30 set 2 (tripod, sun, foliage) | 1176 | 0.60 / 0.53 | 7 | 36 to 16 | 8 | 41% |
| Estatoe 9034 (still) | 1177 | 0.76 / 0.53 | 5 | 26 to 6 | 1 | 98% |
| Estatoe 9042 (water, hand-held) | 1178 | 0.74 / 0.53 | 6 | 67 to 19 | 9 | 66% |
| Estatoe 9046 (water, foreground) | 1177 | 0.73 / 0.53 | 6 | 103 to 26 | 13 | 35% |
| Estatoe 9058 (rock close to the lens) | 1176 | 0.72 / 0.54 | 5 | 54 to 15 | 7 | 68% |

(compactness 3 for all five rows.) **Compactness matters more than the tile count**: on set 2 and 9046, at
about 1200 tiles, compactness 0.5 / 1 / 3 gives edge recall 0.81 / 0.77 / 0.60 (set 2) and 0.80 / 0.85 / 0.73
(9046); at 600 tiles 0.70 / 0.66 / 0.50 and 0.68 / 0.75 / 0.63; at 2400 tiles 0.92 / 0.89 / 0.76 and 0.92 / 0.95 / 0.87,
against a grid at 0.40 / 0.53 / 0.71 for those counts: tiles follow the picture's edges clearly better than a grid
(about +0.25 at 1200 tiles with compactness 1) but not perfectly. Regions after absorbing stay at 13-29
whatever the tile count (more tiles make more raw regions, which absorbing folds back), so the plan's
5-20 on a typical frame holds with an absorbing threshold of 0.25-1% of the picture; the hand-held brackets
with water and a near foreground (9046) are the top of the range. Time, in seconds, at the working size:
the working picture 0.1, the segmentation 0.02-0.2 (4.6 s in the one case of compactness 0.5 with 600 tiles
and a busy picture, from the probe's naive small-piece absorption, which scans the picture once per
piece; a union-find with border counts would not), eligibility and regions 0.08; for scale the merge
itself (load 1.8 + engine 2.7 on this machine) is the cost, and the segmentation is under a tenth of it.
Pictures: `_pictures\hdr-wp4\seg\<set>	iles-and-regions.png`.

**What this does not settle** (to decide before the UI): the three eligibility thresholds and the reasons
shown to the user ("Bright: 12% clipped" needs the per-tile numbers kept); whether the Draft re-render
(weights times the user's overrides) is under 300 ms at 1/4 resolution (not measured; the engine's
weighting and merge stage takes 0.2-0.5 s at full size, so 1/16 of the pixels should be tens of
milliseconds, but it has to be measured on the real code path); and the persisted mosaic (tile
ids, regions, algorithm version, shifts, source identities).

### 11.1 With the Tech Lead's rulings, the Draft measured, the persisted mosaic defined (2026-09-13)

Rulings applied to the probe: SLIC at about 1200 tiles, compactness 1; pieces under 0.5% of the picture
absorbed by union-find with border counts (nothing rescanned); the three eligibility thresholds are the
named constants `CLIPPED_MAX` 0.20, `CRUSHED_MAX` 0.20 and `MOVED_MAX` 0.25 side by side (starting values,
tunable), and the per-tile, per-exposure percentages are kept (the reasons shown to the user are made from them).

| set | tiles | edge recall (grid ~0.53) | regions | over 1% | largest regions | segmentation | **Draft render, 1/4 size** |
|---|---|---|---|---|---|---|---|
| Sunrise Jul 30 set 2 | 1174 | 0.77 | 11 | 8 | 41 / 30 / 17% | 0.02 s + 0.07 s | **25 ms** |
| Estatoe 9034 (still) | 1233 | 0.87 | 1 | 1 | 100% | 0.03 s + 0.08 s | **25 ms** |
| Estatoe 9042 (water, hand-held) | 1229 | 0.87 | 10 | 7 | 68 / 9 / 7% | 0.03 s + 0.07 s | **25 ms** |
| Estatoe 9046 (water, foreground) | 1205 | 0.86 | 17 | 10 | 40 / 28 / 10% | 0.03 s + 0.07 s | **25 ms** |
| Estatoe 9058 (rock close to the lens) | 1207 | 0.87 | 11 | 6 | 67 / 19 / 6% | 0.03 s + 0.07 s | **25 ms** |

The union-find absorption takes the segmentation's slow case (4.6 s) to 0.03 s; regions land at 1-17 (the
still bracket is one region, as it should be: nothing in it is a problem), against the plan's 5-20 for a
typical frame. **The Draft re-render is 22-28 ms per edit against the 300 ms target**, at 2048 x 1366 (1/4 of an
8192-wide frame), on the code the probe has for it: the exposures binned once to RGB at that size (one-off 0.06-0.11 s,
read where the engine's alignment puts them: without the alignment shifts a hand-held bracket shows
doubled edges, which the first version of the probe did, and the render below is made with them), then per
edit the engine's weights (the hat on each exposure's own value, by exposure time, zero where unusable, scaled by
(1 - moved)) times the user's choice per region (Exclude: zero; Include: at least 15% of the weight there, D3's
floor; Auto: unchanged), summed and tone-mapped, across all cores. An edit that changes one region's choice for
one exposure re-renders the whole Draft: 10x under the target before any caching. What it leaves out and the
real path must add: the alignment's sub-pixel handling (whole-pixel shifts here), the engine's neighbour rule
(E2) on binned data, and the display transform of the real preview.

**The persisted mosaic** (Tech Lead's review, 2026-09-13: it lives in the catalog; undo, reopen and the Draft need it, and it is
never re-made silently). One catalog row per merge, beside the merge's recipe and history entry, so undo, relink, backup and
delete cover it; a catalog table means a schema number, claimed when it is built and coordinated with #590's v16. The JSON below
is the row's text column and the label map is its blob (about 350 KB); if a file is ever needed it goes under the app's data
folder keyed by the merge's uuid, never next to the photos. (The 4b recipe, still loose `hdr-recipes\<entry id>.json` files in
local data, moves into the same row when the table is built: the request, the file it made, the Problems picture's shares.)

```text
merge:     <merge uuid>                                          // the row's key; the history entry names it
version:   { "algorithm": "slic-1", "engine": <hdr::ENGINE_ID>, "constants": { clipped_max, crushed_max, moved_max,
             min_region, tiles, compact }, "format": 1 }
sources:   [ { "photo": <the photo's catalog uuid>, "size", "mtime", "ev", "role" } ]   // identity: the uuid, with size and
                                                                 // mtime as the content check; never the path (relinks and
                                                                 // moves change paths); listed in the order of every list below
alignment: [ { "kind": "shift", "half_px": [dx, dy] } ]          // per source, a tagged value (a later alignment kind adds
                                                                 // its own `kind`, e.g. a homography, without a new format)
working:   { "w", "h", "half_px_per_pixel": 8 }                  // the label map's size and what a pixel of it is
tiles:     N, label map (the blob): tile id per working pixel, u16 little-endian (about 350 KB at 512 x 341)
tile_stats: per tile, per source: { clipped, crushed, moved } as shares 0..1 (u8 percent is enough); `usable`
            is derived from them and the constants, never stored, so a changed constant needs no re-segmentation
regions:   [ { "id", "tiles": [tile ids], "parent": null | region id, "choice": [ "auto"|"include"|"exclude" per source ] } ]
next_region_id
```

Rules: tile ids are the segmentation's output and stay as they are for the mosaic's life; region ids are never
reused (Refine gives its children new ids and records the `parent`; Recombine of siblings removes them and
restores the parent); the choices are stored by region id and the regions by tile ids, so they survive the
preview-to-full-resolution scale (a full-size pixel finds its tile through the label map, nearest). Opening a merge
whose sources, alignment, engine id or algorithm version differ from the stored mosaic's does not use it: the
screen says the mosaic is out of date and offers to make a new one (the choices are then re-asked, not guessed).
Every edit (a choice, a Refine, a Recombine) is a library history entry on the mosaic like any other; its command ids
(working id `hdr.region.set`) are named together with JW's item 157 (the verb `cancel`, `task.cancel`, `hdr.merge.run`, the merge
id): the working ids stay until then. A merge's undo removes its mosaic row with its file (the row is deleted in the same step).

