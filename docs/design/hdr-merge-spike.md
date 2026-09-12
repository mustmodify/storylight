# HDR WP3 — engine spike report

**Status:** 2026-09-12, Storylight Todos 1 (todo #564, continuing #513). Harness
design: @docs/design/hdr-wp3-spike-design.md. Plan: @docs/design/hdr-merge-plan.md
WP3. Code: `crates/pipeline/examples/hdr_spike.rs` (about 1,000 lines, 4 unit tests)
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

All in `E:\Photography\2026\Juniper Picnic 91, 2026`; roles from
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
  `…\spike\set2\_T1A5939-SL-HDR.dng` (the sun set) in Lightroom, and tell me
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
  `lightroom-half.png` (no Lightroom merge of these sets exists).
