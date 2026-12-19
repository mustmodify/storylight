# Calibrating Storylight against Lightroom

How we fitted Storylight's sliders to Lightroom's, so it can be done again (a new
camera, a new Lightroom version, a slider that drifted). Written by Dev-2 after
#543; the other items are summarised from the session doc and their own
write-ups. The JW side of every export is in
[lightroom-export-session.md](lightroom-export-session.md); this doc is the other
half: what we do with the files.

## 1. What was calibrated

| Item | What | State |
|---|---|---|
| #543 | Blacks, Shadows, Highlights, Whites, Contrast, Vibrance, Saturation fitted to tables measured from Lightroom (`crates/pipeline/src/lr_tone.rs`); Exposure, Clarity and positive Dehaze checked and left; negative Dehaze scaled to 0.22 | landed |
| #604 | lens corrections (distortion, vignetting, CA) against a lens-on / lens-off pair per lens and focal length | batch B |
| #71 | Lightroom's Auto (tone and white balance) against 28 raws | batch C |
| #78 | sharpening and noise reduction | batch D |
| #76 | demosaic, 1:1 comparison | batch E |
| #544 | baseline exposure by ISO (`base_tone::ISO_BASELINE`, Canon R5 only) | landed on the 17 zeroed exports JW had already made for other batches; batch G was not needed |

The method below is the one #543 used; the others reuse its habits (deltas
against Lightroom's own zeroed export, a central crop, embedded settings as the
record of what Lightroom did).

## 2. Where the exports live

`%USERPROFILE%\storylight-wt\_pictures\lr-export\`, one folder for every batch, no
subfolders. Names are JW's: `<raw> <state>.jpg`, for example
`_T1A3847 black -20 .jpg`, `_T1A4849-2 zeroed.jpg`, `_T1A4849-2-14.jpg` (Lightroom's
own "-2", "-3" suffixes when a name repeats). **The file name is not trusted**;
the settings embedded in the file are (section 5). `tools/lr-calibration/sliders.py`
maps each photo and slider value to the file that holds it, read from those
embedded settings.

## 3. JW's side

See the session doc for each batch. What it depends on:

- Virtual copies only; never save metadata to the files.
- **Zeroed** means profile Adobe Standard, White Balance As Shot, every Basic
  slider 0, tone curve linear, no crop, **and Profile Corrections and Remove
  Chromatic Aberration unchecked**. Lightroom's defaults turn both on. The first
  A/A+ exports (_T1A3847, _T1A4597-2, _T1A4849-2, _T1A7407) were made with them on
  (`crs:LensProfileEnable="1"`, `crs:AutoLateralCA="1"`); later ones (batch H, B's
  "lens off") are true zero. This did not move the #543 fits (section 6).
- Export preset "SL calibration": JPEG quality 100, sRGB, full size, no output
  sharpening, **All Metadata** (this embeds the slider values), no watermark.
- Batch C (Auto) is the exception: Profile Corrections and Remove CA **on**
  (lens correction is Storylight's default, #688), and each export is scored by
  its own `LensProfileEnable`.
- Auto: **Auto WB first, then Auto.** The order matters: Auto then Auto WB gives a
  different result, because the white balance changes the pixels Auto optimises on.
  Storylight's Auto-tone (#71) runs on white-balanced pixels in the same order.

## 4. Picking photos

- **Only photos in JW's Lightroom catalog.** Most of `<photo library>` is not in
  it. Ask which folders are; do not guess. A photo that is not in the catalog
  cannot be exported.
- To find candidates by lens, focal length or ISO, query Storylight's catalog
  read-only (`mcp__storylight__*`, or `sqlite3 -readonly` on the catalog file
  copy): the EXIF columns hold lens model, focal length and ISO. Never write to
  the catalog for this.
- Look at the previews before asking JW to export. A lens check needs a straight
  line near the frame edge (a roofline, a plank wall, a pole) or a bright edge in
  a corner, and an even sky for vignetting. A slider check wants a spread of tones
  and some colour; a near-black or near-white frame teaches nothing.
- Keep each raw's own file name. Several folders repeat camera frame numbers, so
  the builder finds the raw by folder and capture time, not by number alone.
- Check the raw still exists on the drive as `.CR3` before listing it. (JPEG-only
  folders, such as Roller Derby and En Vogue, cannot be used for raw questions.)

## 5. Checking an export before using it

Every export carries Lightroom's settings as `crs:` tags in its XMP. Read them
(Pillow's `info["xmp"]`, or `exiftool -xmp:all`):

- the slider you changed: `crs:Exposure2012`, `crs:Contrast2012`,
  `crs:Highlights2012`, `crs:Shadows2012`, `crs:Whites2012`, `crs:Blacks2012`,
  `crs:Vibrance`, `crs:Saturation`, `crs:Clarity2012`, `crs:Dehaze`;
- that **everything else is 0** (an earlier "zeroed" turned out not to be, and
  so did a vibrance export that carried a saturation);
- `crs:LensProfileEnable` and `crs:AutoLateralCA` (1 means corrections on),
  `crs:LensProfileName` (which profile Lightroom picked), `crs:ProcessVersion`,
  `crs:CameraProfile` (Adobe Standard), `crs:Temperature`/`Tint` (As Shot);
- file name versus tag: when they disagree, the tag wins, and `sliders.py` is
  corrected to it.

## 6. Measuring (#543)

The effect of a slider is **a delta against Lightroom's own zeroed export of the
same photo**, never an absolute comparison with Storylight: the two start from
different pictures (the default look, the baseline offset, the lens correction),
but the *change a slider makes* should agree.

1. **Convert the exports.** Resize each Lightroom JPEG to 1024 px on the long
   edge and save PNGs under `_pictures\lr-compare2\lr_small\<stem>.png`
   (`measure_*.py` read them from there).
2. **Render Storylight** for the same raw and values with the real display
   shader (no approximation of it), at the same size, for each slider:

   ```
   set STORYLIGHT_STRIP_RAW=<photo library>\<collection>\_T1A4597-2.CR3
   set STORYLIGHT_STRIP_SLIDER=whites
   set STORYLIGHT_STRIP_VALUES=-1,-0.6,-0.2,0,0.4,0.8
   set STORYLIGHT_STRIP_WIDTH=1024
   set STORYLIGHT_STRIP_DIR=%USERPROFILE%\storylight-wt\_pictures\calib543\sl\huntsp\whites
   cargo test -p storylight-pipeline slider_strips -- --ignored --nocapture
   ```

   (Hold a build lease first; the values are the UI's -100..100 as -1..1,
   Exposure in stops. A new slider needs a row in the match in
   `crates/pipeline/src/tests/slider_strips.rs`.) The output is
   `<slider>_<value>.png` files, `+000` being the zero render.
3. **Measure**, from `tools/lr-calibration` (edit `ROOT` at the top of each
   script to your folders):
   - `python measure_slider.py <slider> > <slider>_results.txt`: per photo and
     value, the change in display level by **tone of the zero render** (nine bins
     0-16 ... 224-256), plus the change of the luma percentiles p2..p98, for
     Lightroom and Storylight side by side. Central 60% of the frame (the
     vignetting and distortion are small there), luma only.
   - `python measure_color.py <slider>` for Vibrance and Saturation: the change in
     HSV saturation by the saturation the pixel had without the slider.
   - `python measure_local.py <slider>` for Clarity and Dehaze: local contrast
     (std of luma minus its blur, at three scales), relative to zero.
   - `python aggregate.py < <slider>_results.txt` averages the photos into one
     table.
4. **Fit.** `python gen_lr_tone.py <repo root>` rewrites the tables in
   `crates/pipeline/src/lr_tone.rs` and the constants in
   `crates/pipeline/src/shaders/pipeline_common.wgsl` from the `*_results.txt`
   files (the measured values are kept in `tools/lr-calibration/`).
   `gen_lr_color.py` does the same for the two colour sliders. Rows at -100 and
   +100 are extrapolated from the last two measured rows: the least certain part
   (batch H measures them).
5. **Re-measure** with the new shader, writing `<slider>_after_results.txt`
   (`SLDIR=sl_after`), and compare "before" and "after" to Lightroom.

### What was accepted

- Tone sliders: Storylight's effect by tone bin within a few display levels (of
  255) of Lightroom's at the measured values; compare each `<slider>_results.txt`
  (before) with `<slider>_after_results.txt` (after) for the actual gaps.
- Colour sliders: within 0.03 of HSV saturation.
- Exposure and Clarity: already agreed; left alone. Positive Dehaze agreed;
  negative Dehaze was far too strong and is scaled to 0.22 (fitted on one photo
  and value).
- **The lens question** (2026-10-03): the first exports had lens corrections on.
  Lens correction multiplies each pixel by a gain that depends on its distance
  from the centre, and moves pixels; both the value export and the zeroed export
  carry it identically, so deltas cancel it. Measured: Lightroom's zero minus
  Storylight's zero rises about +9 to +15 levels from centre to corner, but only
  about 4 levels across the central 60% box, which moves a tone bin by under one
  level of slider effect, below the fit's own residual. Vibrance and Saturation
  are ratios (unchanged by a gain), as is Exposure. No re-export was needed.

### The tests that pin each fit

In `crates/pipeline/src/lr_tone.rs`: the tables read back the measured numbers;
zero does nothing; monotone in the value; Contrast pushes the ends apart; each
slider stays in its part of the tone range; the shader reads the tables where
they are (texel order). In `crates/pipeline/src/lib.rs`:
`the_light_sliders_move_a_raw_as_lightroom_does_and_leave_a_jpeg_alone`,
`vibrance_and_saturation_move_a_raw_as_lightroom_does`, and the two Dehaze tests.
Run the whole set with `cargo test -p storylight-pipeline` (about 100 s, GPU
needed). The tables apply to raws only (`raw_look`); a JPEG is not touched.

## 7. Known gaps

- **Positive Vibrance depends on the picture**: one table by saturation is the mean
  over the photos measured; individual pictures differ from it. Why Lightroom's
  Vibrance differs by picture is not established.
- **Exposure at +1.5 and +2.5 EV, the darkest tones**: the one place the Exposure
  comparison does not agree; left as is.
- **The -100 and +100 ends** (batch H, refitted 2026-10-25): the seven tables now read the measured +-100 rows
  (`gen_lr_tone.py` and `gen_lr_color.py` extrapolate an end only when it has no export), from two raws (_T1A4597-2,
  _T1A4849-2). Before and after, per slider and photo, in `tools/lr-calibration/ends_results.txt`: the mean error over the tone bins
  falls (Blacks 4.9 to 2.0 display levels, Shadows 4.4 to 1.3, Highlights 6.4 to 4.6, Whites 6.0 to 5.0, Contrast 3.3 to 2.8) and
  Vibrance +100 on the bird comes up from -0.129 to -0.077 of mean saturation. What is left is the two photos disagreeing:
  Lightroom's Whites +100 lifts the sunrise's median by 36 and the bird's by 19, Contrast +-100 and Highlights differ in the same
  way, so one table by tone cannot match both (it is their mean). Two fit rules had to give: Blacks -100 moves the brightest tones
  by about 4 levels (the "leaves pure white alone" test allows 6 at the ends), and a table row that dips below the one before it
  (Vibrance +100 for the most saturated pixels) is held at the one before.
- **Clarity, Dehaze and Texture ends** (same file): Clarity +-100 agrees (local contrast within 0.03-0.06 of Lightroom's), positive
  Dehaze agrees. Negative Dehaze -100 is too weak for the sunrise (Storylight's local contrast 0.53 against Lightroom's 0.28-0.40)
  but about right for the bird (0.53 against 0.57-0.61): a steeper negative curve fitted the sunrise and over-shot the bird (0.38 against 0.57),
  so the 0.22 scaling stays (the two photos' mean error was no smaller with it). **Texture is not refit**: it is a fine-radius
  effect, and at 1024 px Lightroom's has been downsampled away while Storylight's is drawn at the 1024 px source (Texture +100:
  local contrast 2.0-2.5 against Lightroom's 1.1-1.3), so the comparison measures the scale, not the slider. It needs 1:1 crops
  of full-size exports and renders.
- **Baseline exposure by ISO (#544)**: fitted on 17 R5 frames (`tools/lr-calibration/baseline_by_iso.py`,
  frames in `baseline_by_iso_frames.tsv`). Before, the EV that made our median match Lightroom's zeroed export was
  about +0.2 at ISO 125 to 200, 0 at ISO 100 (one usable frame), and -0.05 to -0.14 from ISO 400 up; after
  `ISO_BASELINE` it is within 0.01 EV on 12 of the 16 frames with a usable median and within 0.1 on 15. **The fit is in-sample**: the same
  frames set the table's rows, so the residual says the rows read back, not that they predict a new frame. Open:
  ISO 6400 and the step between 200 and 400 (nothing measured; Lightroom's own table steps at 250); the one frame still
  off, `_T1A6246-2` (ISO 12800, lens on, -0.27, where the lens gain at the centre is the likely cause); one scene dark enough to be useless (`_T1A5864`). Applies to a Canon EOS R5 only, in
  `baseline_gain` (lib.rs), which `decode_source` feeds the ISO through `rawread::ISO_TAG`.
- Only one photo and one value of negative Dehaze, Clarity and positive Dehaze
  were exported.
- **Lens corrections (#604), vignetting**: `examples/lens_vs_lr.rs` on five batch B raws (Lightroom
  exports with every slider zero, lens corrections off against on) shows the lensfun distortion matching
  Lightroom's (edge patches within 0.7 px at 1024 px on the three RF 15-35 shots, 1.2 px on the 70 mm EF
  shot) but the vignette lift stronger than Lightroom's. Corner-to-centre brightness, on over off: 2.51
  against Lightroom's 1.98 (15 mm f/2.8), 2.07 against 1.74 (25 mm f/2.8), 1.53 against 1.38 (15 mm f/16);
  EF 70-200 f/4L 1.01 against 1.05 (70 mm) and 1.01 against 1.46 (200 mm f/4, where lensfun may have no
  vignetting entry). Left as lensfun gives it: one factor from three photos is too thin. The fringe
  measure did not separate the corrections (Lightroom's own export barely changes), so no verdict.
- The tables are measured on Canon R5 raws with Adobe Standard. Another camera or
  profile is untested.
