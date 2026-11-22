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
