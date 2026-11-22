# Image processing: what we are not sure of (for discussion with JW)

**Tech Lead, 2026-11-21.** JW: "Put together a list of image-processing topics we aren't as confident about for future
discussion." Each item says what we believe, why we are not sure, and what would settle it. Sources: the todos named,
and `docs/design/unmeasured.md` §F and §G. Numbered from the conversation's running counter so JW can answer by number.

## Noise

- **264. AI denoise (#933, in progress).** It cleans a 45 MP raw in about 90 s on JW's card and matches the reference
  model within 0.03 levels. Not sure: whether the seams between the tiles it works in are invisible at 100%; whether to
  mix some of the original grain back (the Review Desk set q933-seams waits on JW); whether 10 GB of cleaned photos is
  the right amount to keep. JW has ideas here ("OH OH OH I have some interesting things on that").
- **265. Ordinary noise reduction (#78).** The noise estimator is written; the slider's shader is not built. Colour noise
  reduction was matched to Lightroom on **one** R5 frame at ISO 800. Not sure: other ISOs and other cameras. Settle:
  side-by-side exports at ISO 100, 3200 and 10000, and a 5D Mark III frame.
- **266. High-ISO shadows (#546).** At ISO 10000 Storylight's shadows are bluer and noisier than Lightroom's. Not sure
  whether it is the colour profile, the black level or the noise reduction.

## The look: colour, tone and matching Lightroom

- **267. The default look was fitted on one camera.** It comes from one R5 frame and is applied to every raw. Non-R5
  raws may open about a stop off. Related: Camera Standard is 15 to 30 levels darker than Lightroom's Adobe Standard
  (#547); Camera Matching profiles get no baseline exposure (#495); "Adobe Color" is not a profile file we can read
  (#125); profiles are verified on one graphics card only (#126). Settle: the calibration tool on a 5D Mark III frame
  and two more R5 frames.
- **268. The sliders against Lightroom's (#800).** Tone-slider weights were tuned before a gamma change and not re-tuned;
  negative Dehaze and Clarity were fitted on one photo at one value. Settle: 2 to 3 photos at 3 values each.
- **269. Sharpening.** Matched on one frame at one ISO; the fit-to-window view is not calibrated at all.
- **270. Fit view against full size.** The small view applies the edit to an averaged picture, which can differ from
  the full-size result near bright highlights. Read from the code, never measured. Settle: compare 10 frames.
- **271. Highlights and Shadows.** They work over a blurred "base plane" whose size (1.5% of the photo) came from another
  program. Too small gives halos, too large gives a flat look. Settle: JW judges strips at 0.75%, 1.5% and 3%.

## Automatic edits

- **272. Auto (#749).** Lightroom-style Auto white balance and sliders worked out per photo, plus Auto Texture. Not sure:
  how close it is to what JW would choose across many kinds of photo. Parked meanwhile: Auto overwrites edits made while
  it runs over many photos (#977; JW: "not worry about auto for now").
- **273. Encrisp on mixed frames (#924).** On a photo that is half hazy and half clear, it may open up both halves the
  same amount instead of treating each on its merits.

## Removing things

- **274. Spot and distraction removal (#913, in progress).** The fill is made at working size and enlarged for 100% and
  export, so it may look softer than the photo around it. Grain is added to match. Not sure: whether the softness shows,
  and whether the grain matches on high-ISO photos.

## HDR merge

- **275. HDR merge thresholds.** Several were set on a few brackets and never swept:
  - what counts as clipped or crushed (the R5 gives no true black reference);
  - the ghost threshold (0.5 stop, "to start"), which decides whether moving leaves smear or too much is masked;
  - the weight ramps;
  - which regions are offered.

  Settle: a sweep over the Sunrise and Estatoe brackets. JW picks the ghost threshold by eye.

## Masks

- **276. Mask edges and limits.** Precise-edge masks are stored at 1024 px, so fine edges (hair, twigs) soften at full
  size (#861). Masks over a component cap are dropped without saying so (#934).

## Measuring photos (for culling and ranking)

- **277. Sharpness.** The sharpness map is still research (#809). Face-sharpness ranking was put away (#187). Not sure:
  how well "sharpest" matches JW's own pick in a stack.

## Rarer cameras and outputs

- **278. Non-Bayer sensors (#740).** Fujifilm X-Trans, four-colour and monochrome raws are not developed properly.
- **279. Small differences between builds.** Debug and release builds bucket the histogram differently (#599); the new
  shader compiler rounds 1 in 255 differently from the old one. Both are believed harmless.

## What LightCraft's tickets say (read 2026-11-21)

JW: "Look up the GitHub repo storytold/lightcraft And search for demosaic, denoise, sharpening, all of those things. I
believe we will find useful information in in open and closed tickets on those topics." Three readers went through about
150 tickets and checked each finding against our code. Nothing was copied; these are their findings in our words, with the
ticket to read. `LC #N` is https://github.com/storytold/lightcraft/issues/N (it redirects for pull requests too).

**Most likely to matter, and cheap to check**

1. **We clamp sensor noise at black before noise reduction (266, 264).** Cutting off the negative half of the noise leaves
   a raised, tinted floor that white balance and the colour matrix then colour. LC #2598, #840: moving the clamp after noise
   reduction took high-ISO shadow colour error against the camera JPEG from +0.50 to −0.01. We clamp right after black
   subtraction (`demosaic.wgsl`, `norm_at` and `site()`), again in `denoise.wgsl`'s `chroma()`, and the AI denoise wrapper
   clamps its input. The strongest candidate for "bluer, noisier shadows at ISO 10000". Check: render with the clamp moved
   after noise reduction; compare dark flat patches.
2. **Highlights/Shadows' blurred base (271, 268).** LC #523 (365 raws against Lightroom): the guided-filter base we took from
   LightCraft closes only 12–16% of the gap to Lightroom on bright tones. LC #4100 (54 raws): a plain Gaussian at σ 2–4% of
   the long edge beats it, and a fine-plus-coarse pair is better still. Also a unit slip: our 1.5% is a box radius
   (`BASE_RADIUS_FRAC`, about σ 0.87%), theirs is a sigma. Check: add a plain Gaussian at 2–4% to 271's strips.
3. **The file's white level is not always where the sensor clips (new; 275, highlights).** LC #548, #2053, #3805, #3097:
   files state a white level the data stops short of, or goes past (some R5 Mark II frames have samples above it); blown
   areas then turn magenta, or 0.2–0.4 EV is lost with a hard ring in skies. We take the stated level as it is. Check: a
   histogram of the top values on JW's R5 and 5D Mark III frames.
4. **Black level per photosite colour (266, 267).** LC #615, #733, #1069: one averaged black for all four sites was 47 DN high
   on a 5D Mark III. We use only the first of the four stated levels. Check: our `black_probe` on R5 and 5D Mark III.
5. **A second demosaic still runs before white balance (new).** LC #1328 (fixed there): demosaicing an unbalanced mosaic gives
   green/cyan rims on bright edges and wrong-coloured thin lines (rim pixels 20.4% → 1.2% once fixed). Our main demosaic (RCD)
   is already balanced first; the other one (Malvar-He-Cutler) is not, and it still makes smaller-than-full exports,
   measurement crops and patches.

**Worth a test frame or a measurement**

6. **Colour profiles (267).** LC #4099: Camera Raw applies a profile's tone curve to the largest and smallest channel, the
   middle one keeping its place (within 0.26 of Camera Raw; per channel misses by 0.86). We apply it per channel, and before
   the LookTable, where the DNG SDK seems to put it after: to check against the SDK. `BaselineExposureOffset` and
   `DefaultBlackRender` are read but never used in the render (fits #495). Per-camera exposure offsets (LC #2854, #2616,
   #4099) are R5-only for us.
7. **Sharpening gated by noise (269).** LC #1030, 257 cameras: default sharpening mostly sharpens grain (1.5× the camera
   JPEG's grain for 0.9× its detail); skipping any boost smaller than the noise at that brightness allowed stronger
   sharpening with less grain. We already have the per-brightness noise table, so this is cheap. Their measuring method
   (grain and detail ratios per ISO band) would give 269 more than one frame. LC #3869: deconvolution sharpening, +21% edge
   slope, −29% flat-area noise, at twice the export time.
8. **AI denoise (264).**
   - LC #4845: a grid pattern where blue is near clipping and green near zero. Fix: pass near-clipped photosites through.
   - LC #2355: the model's output scale differs per channel in dark tones, and warm night frames lost 6–9 levels of red. Our
     check compares with the reference model, not with the input's mean colour; add that check.
   - LC #1828: their Amount mixes the original back in, 50 by default, because 100 gave halos and waxy skin. This is the
     simplest answer to our grain question.
   - LC #3377: fp16 overflowed to NaN; we have no per-tile NaN fallback.
   - LC #3279: mirror the margin at the photo's border tiles.
   - LC #1760, #1812: check the weights' licence chain, which is the hosting question (217).
9. **Single hot photosites (new; 265, 264).** LC #1345: they survive every noise reduction as coloured dots and show more once
   the noise around them is gone. A filter on the mosaic replaced 0.009% of photosites in under a second.
10. **Fit view against full size (270).** LC #1129: Clarity, Texture and Sharpening brighten the mean at full size but not in
    the averaged fit view (8 levels apart). LC #2340: the chain that shrinks for fit view lost most of the finest detail.
    **New:** LC #1115, #2801: lateral chromatic aberration looks different in a binned preview and a full demosaic, so one
    correction for both (as we do) is right at one zoom and wrong at the other.
11. **Sliders against Lightroom (268).** LC #523, #146, PR #3923: Lightroom's Highlights and positive Whites adapt to each
    photo (white point from the 99th percentile; Highlights' strength varies about 0.2–0.7 per photo), and Highlights and
    Shadows weaken each other when used together. Our fixed tables can't capture that; expect combinations to overshoot by
    about 15–25%. Their method is worth copying: pair exports from one session only, add sentinel files, compare responses.
12. **Auto (272).** LC PR #628 reached the same recipe-plus-exposure shape we use. Risk for us: our Auto measures the display
    picture after the look, so refitting the default look (267) would silently move Auto.
13. **HDR merge (275).** LC PR #1715: a moving clipped highlight (a star, a car roof) became a black hole with a ring, and
    motion in near-black sky wasn't caught. Our ghost mask has the same blind spots; add both to the threshold sweep.
14. **Mask edges (276).** LC #3272, PR #3298: refine a mask's edge from the model's raw scores, not its 0–1 coverage, or a
    1–2 px halo shows under mask Exposure. Check which we do.
15. **Removal fills (274).** LC #2359, PR #2367: blending the fill back with the feathered edge left the removed object
    showing in the outer 40% of the radius. Their grain test: noise inside the fill at least 0.7 of the surroundings'.

The readers' notes, one file per ticket, are in the Tech Lead's session scratchpad (not kept).
