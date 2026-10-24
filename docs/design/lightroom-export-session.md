# One Lightroom session: every export the calibration work needs

**For JW.** (What we do with the files: [lightroom-calibration.md](lightroom-calibration.md).) Tech Lead, 2026-09-20. This replaces question 170 (the Blacks
batch), so you sit down in Lightroom once instead of five times. It collects:

| Batch | For | Exports | Needed |
|---|---|---|---|
| A | #543 slider calibration, Blacks | 6 | yes |
| A+ | #543, the other five Light sliders | 30 | if you have time |
| B | #604 lens corrections, one photo per lens | 10 (12) | yes |
| C | #71 Auto, Lightroom's Auto on 28 photos | 28 | yes |
| D | #78 sharpening and noise reduction | 11 | yes |
| E | #76 demosaic, 1:1 comparison | 3 | yes |
| F | #626 E3, your own Lightroom HDR merge | 1 | yes |
| G | #544 baseline exposure at four ISOs | 4 | yes |
| H | #543 the slider ends, -100 and +100 | 28 | yes (small, quick) |
| I | #361/#360 Camera Matching profile check | 2 | yes (two clicks) |

## STILL NEEDED (checked 2026-10-24 against the 273 files in `lr-export`): 30 exports

The Tech Lead read the Lightroom settings embedded in every export already in
`C:\Users\jw\storylight-wt\_pictures\lr-export\`. **Batches A, A+, B, C, D, E, F and G are DONE**,
under your own file names (see "What's already there" below). Only two batches are left:

| Batch | What | Exports |
|---|---|---|
| H | The slider ends, -100 and +100, on `_T1A4597-2` and `_T1A4849-2` (section H below). The files there stop at -80 / +80, and you do use the ends (your own `_T1A2651` edit has Highlights -100). | 28 |
| I | One R5 raw, zeroed, under Camera Standard and under Adobe Standard (section I below) | 2 |

That's 30 exports, about ten minutes. Everything else below is kept for reference.

**COMPLETE (2026-10-24 14:42).** JW exported both batches. For builders, every file is identified by its EMBEDDED settings, not its name (Lightroom's own numbering):
- H: `_T1A4597-2-34` to `-54` and `_T1A4849-2-44` to `-63`. Both raws have ±100 on all ten sliders (Contrast, Highlights, Shadows, Whites, Blacks, Texture, Clarity, Dehaze, Vibrance, Saturation), one slider each, the rest at 0, Adobe Standard.
- I: `_T1A8270-4` is Camera Standard and `-5` is Adobe Standard. Both are zeroed: As Shot WB 4650/+29, Linear curve, lens off, sharpening 40, colour NR 25, no crop, PV 15.4, with the same Exposure -0.07 on both, so the pair differs only by profile. Extras: `-6` is Adobe Standard with the Adobe Vivid look, and `-7` has the Modern 01 look.
- To find any export by its settings, read the XMP block that holds `crs:Exposure2012`. A JPEG can hold several XMP blocks (C2PA), so take that one, not the first.

### What's already there (by batch)

- **A and A+, sliders:** `_T1A3847` (Blacks, Highlights, Shadows and Whites at -20/-60/+40, Contrast at -20/-60/+40/+80, exposure steps) and
  `_T1A4849-2` and `_T1A4597-2` (every Light slider at -20/-40/-60/+40/+80, plus Vibrance, Saturation, Clarity and Dehaze). Other values
  than the table below, but they cover the same range, and calib543 already used them.
- **B, lens:** `_T1A7428` (15 mm), `_T1A7420` (25 mm; its "on" export has profile correction only), `_T1A7405` (35 mm), `_T1A1176` (70 mm), `_T1A0983`
  (200 mm) and the optional `_T1A5907`, each with corrections on and off (and some with each correction alone).
- **C, Auto:** 35 raws with Lightroom's Auto, most of them also with Auto WB then Auto: BH1A5221, _T1A0257, 0646, 0983, 0995, 1081, 1176, 2651, 3152,
  3445, 4030, 4128, 4357, 4847-2, 4883-2, 5273, 5330, 5338, 5365, 5811, 5864, 5907, 6115, 6160, 6246, 7251, 7295, 7405, 7407, 7420, 7904,
  8244, 8270, 8766, 9034. That's more than the 28 asked for.
- **D, detail:** `_T1A8902` (Sharpening 80, Radius 2.0, Detail 75, Masking 50, Luminance 30), `_T1A7296` (Luminance 30/60/90 and zeroed),
  `_T1A4849-2` (Luminance 30/60), `_T1A7747` (night, zeroed, plus Luminance 20-80).
- **E, demosaic:** `_T1A8902`, `_T1A4849-2` and `_T1A8651`, with sharpening and noise reduction off.
- **F, HDR:** `_T1A5939-HDR`, zeroed.
- **G, baseline exposure by ISO:** zeroed exports at ISO 100, 125, 160, 200, 400, 640, 800, 1000, 1600, 2000, 2500, 3200, 10000 and 12800
  (for example `_T1A8244` at 400, `_T1A7407` at 1600, `_T1A7428` at 3200, `_T1A6115` at 12800). That's a wider spread than the four asked for.

(The earlier plan below asked for 93 exports, 123 with A+. Nothing here is urgent.)

## Which photos must be exact (JW asked, 2026-09-26: "LR doesn't make it easy to find by filename")

Only **four files must be the exact ones** named below, because they match
earlier exports or Storylight's own work:

- `_T1A3847` (PRHS Prom) and `_T1A4849-2` (the bird): batch A compares with
  your earlier exports of these two.
- `_T1A8902` (Witchy Vibe Test Shoot 1): the first sharpening calibration was
  done on it (batch D).
- `_T1A5939-HDR.dng` (batch F): Storylight merged the same bracket.

**Everything else is "any photo of this kind"**; the names below are only
suggestions. Pick whatever is easy to find, and keep each raw's own file name
in the export:

- B, lenses: any photo per lens at its widest focal length, with a straight
  line near the edge.
- C, Auto: any 20 to 30 varied R5 raws (sunrise, night, indoor, portraits,
  snow, birds, ...). Your own picks beat the suggested list.
- D: the high-ISO ones can be any high-ISO shot (the bird covers it); the
  night shot can be any night shot.
- E, demosaic: reuse `_T1A8902` and the bird, plus any branches-against-sky
  photo.
- G, baseline exposure: **any R5 raw at about ISO 400, 1600, 6400 and 12800**,
  one each. You do not need to find them by name: use whichever raw at that
  ISO is easiest (Lightroom's Metadata filter, ISO, will list them).

To find a file by name in Lightroom: the Library filter bar, Text, Filename,
contains (for example `T1A3847`), with All Photographs selected.

## Before you start

- **Use virtual copies** (Ctrl+' in Lightroom) for every variant, so your own
  edits and your sidecars stay exactly as they are. Never save metadata to the
  files for this session.
- **One export preset for everything** (call it "SL calibration"):
  - File type JPEG, Quality 100, colour space sRGB.
  - No resizing (full size).
  - Output sharpening off.
  - Metadata: All Metadata (this embeds Lightroom's slider values in the JPEG,
    which batch C needs).
  - No watermark.
  - Export to the batch's folder below, with the file name given (Lightroom's
    "Custom Name" with the raw's name plus the text after it).
- **Everything goes in one folder**, `C:\Users\jw\storylight-wt\_pictures\lr-export\`
  (where your earlier exports are), with no subfolders (JW, 2026-09-20). The
  end of each file name says which batch it belongs to (`blacks -20`,
  `lens on`, `auto`, `sharpening 80`, `nodetail`, ...). Where a batch below
  says "Folder X", read it as this one folder.
- **"Zeroed"** below means: profile Adobe Standard; White Balance As Shot;
  Exposure, Contrast, Highlights, Shadows, Whites, Blacks, Texture, Clarity,
  Dehaze, Vibrance and Saturation all 0; tone curve linear; no crop.
  - Sharpening and noise reduction at Lightroom's raw defaults: Sharpening 40,
    Radius 1.0, Detail 25, Masking 0, Luminance 0, Color 25.
  - Lens: Profile Corrections and Remove Chromatic Aberration both **off**,
    unless the batch says otherwise.

## A. Slider calibration: Blacks (#543; replaces question 170)

Two raws:

- `E:\Photography\2026\PRHS Prom 2026\_T1A3847.CR3` (ISO 100)
- `E:\Photography\2026\Alderbrook Beach Bird Sanctuary\_T1A4849-2.CR3` (the
  bird, ISO 10000)

Start from **exactly the "zeroed" state of your earlier exports of these two
photos** (`lr-export\_T1A3847 zeroed.jpg` and `_T1A4849-2 zeroed.jpg`), so the
new exports compare with the old ones. Change only Blacks:

| Blacks | File name |
|---|---|
| -20 | `<raw> blacks -20.jpg` |
| -60 | `<raw> blacks -60.jpg` |
| +40 | `<raw> blacks +40.jpg` |

Folder `A-blacks`. Six files, for example `_T1A3847 blacks -20.jpg`.

### A+. The other five Light sliders (only if you have time)

The same two raws and the same zeroed start. One slider at a time, the others
at 0. Folder `A-sliders`, file `<raw> <slider> <value>.jpg` (for example
`_T1A4849-2 highlights -100.jpg`):

| Slider | Values |
|---|---|
| Contrast | -50, +50, +100 |
| Highlights | -100, -50, +50 |
| Shadows | -50, +50, +100 |
| Whites | -50, +50, +100 |
| Vibrance | -50, +50, +100 |

Thirty files. Skipping them costs a later session, nothing else.

## B. Lens corrections (#604)

JW's own 2026 shots use two lenses (the safari rentals are already processed
and Biltmore is not in the catalog), so three photos, plus an optional fourth for
vignetting:

| Lens | Raw |
|---|---|
| RF15-35mm F2.8 L IS USM, at 15 mm | `E:\Photography6\Clover Fair 26\_T1A7428.CR3` (plank walls at the right edge, ceiling at top left, bright stage lights) |
| RF15-35mm F2.8 L IS USM, at 35 mm | `E:\Photography6\Clover Fair 26\_T1A7405.CR3` (head-on to the plank wall: horizontal boards across the top, vertical wall edges near both sides; for the long end's pincushion) |
| RF15-35mm F2.8 L IS USM, at 25 mm | `E:\Photography\2026\Clover Fair 26\_T1A7420.CR3` (plank wall across the top, wall edge at the right) |
| Canon EF 70-200mm f/4L, at 70 mm | `E:\Photography6\Pisgah Walk, Oct 11, 2026\_T1A1176.CR3` (tree trunks at the right edge) |
| Canon EF 70-200mm f/4L, at 200 mm | `E:\Photography\2026\Pisgah Walk, Oct 11, 2026\_T1A0983.CR3` (a monarch on clover against an even blurred background; for vignetting and CA, there is no straight line and the distortion is small) |
| optional: RF15-35 at 15 mm, f/16 | `E:\Photography6\Juniper Picnic 91, 2026\_T1A5907.CR3` (even sky, for vignetting) |

**Swap any of these** for another photo from the same lens at the same focal
length if it has no straight line near the edge of the frame (a roofline, a
pole, the horizon) or no bright edge in a corner. Those two things are what
the check measures. Keep the raw's own file name.

Two exports each, from zeroed. Folder `B-lens`:

| State | File name |
|---|---|
| Profile Corrections **on** and Remove Chromatic Aberration **on** (the profile Lightroom picks) | `<raw> lens on.jpg` |
| Both off | `<raw> lens off.jpg` |

Ten files, twelve with the optional photo.

## C. Lightroom's Auto (#71)

28 raws from different kinds of shoot: sunrise, night, fireworks, indoor
concerts and ceremonies, portraits, prom, waterfalls, snow, birds, flowers,
sunset. All are from folders that are in your Lightroom catalog (the lent
Safari lenses are left out).

For each one: start from zeroed **with Profile Corrections ON** (and Remove
Chromatic Aberration on), the opposite of the other batches. Lens correction is
Storylight's default (JW's ruling #688), Storylight's Auto runs after it, and
the #71 plan scores each export by its own `crs:LensProfileEnable`. Then press
**Auto** in the Basic panel once. Nothing else. Export as `<raw> auto.jpg` to
the one export folder (no subfolder).

If it's easy, also export a second copy, **in this order: Auto White Balance
first, then Auto**, as `<raw> auto wb auto.jpg` (data for the separate Auto WB
button). The order matters, you found: Auto then Auto WB gives a different
result from Auto WB then Auto, because the white balance changes the pixels
Auto optimises on. Storylight's Auto-tone (#71) runs on white-balanced pixels in
that same order, Auto WB first. Your own names `<raw> auto slider.jpg` and
`<raw> auto wb auto slider.jpg` are fine too.

| Folder under E:\Photography | Raws |
|---|---|
| 2026\Juniper Picnic 91, 2026 | _T1A5864, _T1A5917 |
| 2026\Willow Rally 71 | _T1A7295, _T1A7299 |
| 2026\Blue Ridge Ruby Conf 2026 | _T1A3443, _T1A3547 |
| 2026\July Fourth Fireworks | _T1A5365, _T1A5377 |
| 2026\Clover Fair 26 | _T1A7620, _T1A7846 |
| 2026\Gertrude Award Ceremony | _T1A3152, _T1A3247 |
| 2026\Lighting Class March 21 2026 | _T1A1037, _T1A1147 |
| 2026\PRHS Prom 2026 | _T1A3865, _T1A4053 |
| 2026\Estatoe Falls with Meadow Wardens | _T1A9034, _T1A9048 |
| 2026\DuPond Frozen January 2026 | _T1A8748, _T1A8838 |
| 2026\Alderbrook Beach Bird Sanctuary | _T1A4883-2, _T1A5053 |
| 2026\Beach Trip June 2026 | _T1A4357, _T1A5230 |
| 2026\Roadside Flowers | _T1A8270, _T1A8339 |
| 2026\Craggy Sunset June 23, 2026 | _T1A5273, _T1A5300 |

All are `.CR3` and exist on the drive. They were picked by position in each
folder, not by looking at them. **Swap any that's a test shot, a duplicate or a
near-black frame** for a neighbour from the same shoot, and keep its own file
name. The "All Metadata" setting puts Lightroom's Auto values in each JPEG, so
nothing else needs saving.

## D. Sharpening and noise reduction (#78)

`E:\Photography\2026\Witchy Vibe Test Shoot 1\_T1A8902.CR3` (ISO 800), the
frame the first calibration used. (Another `_T1A8902.CR3` exists in "DuPond
Frozen January 2026"; it's not that one.)

From zeroed, change one Detail-panel setting at a time. Folder `D-detail`:

| Change from zeroed | File name |
|---|---|
| Sharpening Amount 80 | `_T1A8902 sharpening 80.jpg` |
| Sharpening Radius 2.0 | `_T1A8902 radius 2.0.jpg` |
| Sharpening Detail 75 | `_T1A8902 detail 75.jpg` |
| Sharpening Masking 50 | `_T1A8902 masking 50.jpg` |
| Noise Reduction Luminance 30 | `_T1A8902 luminance 30.jpg` |

High-ISO noise reduction (JW 176: "i definitely end up taking high-iso shots ...
so good noise reduction is important"). From zeroed, change Luminance only:

| Raw | Luminance | File name |
|---|---|---|
| `E:\Photography\2026\Willow Rally 71\_T1A7296.CR3` | 30 | `_T1A7296 luminance 30.jpg` |
| same | 60 | `_T1A7296 luminance 60.jpg` |
| `E:\Photography\2026\Alderbrook Beach Bird Sanctuary\_T1A4849-2.CR3` | 30 | `_T1A4849-2 luminance 30.jpg` |
| same | 60 | `_T1A4849-2 luminance 60.jpg` |

Also export `_T1A7296` zeroed again with the preset, as
`_T1A7296 zeroed preset.jpg`: the earlier export has no settings embedded.

And one night shot at zeroed, to check the calibration isn't fitted to one
frame: `E:\Photography\2025\Willow Ramble 46\_T1A7747.CR3`, exported as
`_T1A7747 zeroed.jpg`.

Eleven files.

## E. Demosaic (#76)

Three raws, from zeroed but with **all sharpening and noise reduction off**
(Sharpening Amount 0, Luminance 0, Color 0), so only Lightroom's demosaic
differs from ours. Folder `E-demosaic`, file `<raw> nodetail.jpg`:

- `E:\Photography\2026\Witchy Vibe Test Shoot 1\_T1A8902.CR3` (fine detail,
  ISO 800)
- `E:\Photography\2026\Alderbrook Beach Bird Sanctuary\_T1A4849-2.CR3`
  (feathers, ISO 10000)
- `E:\Photography\2026\Maple Morning 25\_T1A8651.CR3` (building edges and
  branches against the sky)

Three files.

## F. Your Lightroom HDR merge (#626, check E3)

One file: `E:\Photography6\Juniper Picnic 91, 2026\_T1A5939-HDR.dng`,
Lightroom's own merge of that bracket. The JPEG exported earlier has Photo
Merge's Auto Tone baked in, so it can't be compared with Storylight's merge.

Set it to zeroed, which turns **Auto Tone off**: Photo Merge's Auto Tone only
set the DNG's Basic sliders, so setting them all to 0 removes it (no need to
merge again, and don't press Auto). Profile Adobe Standard, every Basic
slider 0, no crop. Export with the same preset, to folder `F-hdr`, as
`_T1A5939-HDR zeroed.jpg`.

One file.

## G. Baseline exposure by ISO (#544)

Lightroom brightens a "zeroed" raw by a little that depends on the ISO, and
Storylight's all-zero is not the same: it matched at ISO 100 and 10000 but was
about a quarter of a stop dark at ISO 160 (three photos, which cannot separate
the ISO from the scene). This asks for one more photo at each of **four ISOs**,
so the difference can be measured against the ISO and not against a scene.

Four raws, **any Canon R5 raw at about ISO 400, ISO 1600, ISO 6400 and ISO
12800** (the nearest ISO you can find is fine; one third of a stop off does not
matter). Different scenes are better than four of one thing: a warm sunrise, a
green forest, a concert or studio, a high-contrast or low-key frame, skin
tones, a sky. The raw must still be on the drive as a `.CR3`. Do **not** use the
three already measured (`_T1A3847` ISO 100, `_T1A4849-2` ISO 160, `_T1A7296` ISO
10000).

Zeroed (as above, virtual copy, lens corrections off), exported with the same
preset to the one folder, file `<raw> zeroed.jpg`. **Keep the raw's own file
name and do not put the ISO in it**: the export carries the ISO in its metadata
(the preset exports All Metadata), and the builder reads it there and finds the
raw by its folder and capture time, since camera frame numbers repeat across
your folders. Before you export, glance at the virtual copy's Basic panel: every
slider at 0 (an earlier "zeroed" turned out not to be).

Four files.

## H. Slider ends: -100 and +100 (#543)

The Lightroom slider tables are measured at -60 to +80 and extend to the ends
by a guess from the last two points, so the ends are the least certain part.
Two raws that are already in your Lightroom catalog (the sunrise and the bird),
the same zeroed start as batch A (their `zeroed` / base exports are in the
folder). One slider at a time, the others at 0, and each slider at **-100 and
+100**:

- `E:\Photography6\Meadow Rally 55, 2026\_T1A4597-2.CR3`
- `E:\Photography6\Alderbrook Beach Bird Sanctuary\_T1A4849-2.CR3`

| Slider | Values | File name |
|---|---|---|
| Blacks | -100, +100 | `<raw> end blacks -100.jpg` |
| Whites | -100, +100 | `<raw> end whites +100.jpg` |
| Shadows | -100, +100 | `<raw> end shadows -100.jpg` |
| Highlights | -100, +100 | `<raw> end highlights +100.jpg` |
| Contrast | -100, +100 | `<raw> end contrast -100.jpg` |
| Vibrance | -100, +100 | `<raw> end vibrance +100.jpg` |
| Saturation | -100, +100 | `<raw> end saturation -100.jpg` |

Fourteen files per raw, 28 in all, into the one folder; the `end <slider>
<value>` text in the name is what the builder reads (the embedded settings
confirm the value). Virtual copies, same export preset as every batch.

## I. Camera Matching profile check (#361, #360; added 2026-10-24)

Two fixes to how Storylight draws Lightroom's Camera Matching profiles
(Camera Standard, Landscape, ...) are built but held, because nothing has
compared them with Lightroom yet. One raw, two exports:

- Any Canon R5 raw with colour and a range of tones, for example
  `E:\Photography\2026\Roadside Flowers\_T1A8270.CR3` (any similar photo is fine;
  keep its own file name).

| State | File name |
|---|---|
| Zeroed, profile **Camera Standard** | `<raw> camera standard zeroed.jpg` |
| Zeroed, profile **Adobe Standard** | `<raw> adobe standard zeroed.jpg` |

"Zeroed" as above (virtual copy, lens corrections off). Two files, into the one
folder.

## When you're done

Tell the Code Reviewer "exports done". Each builder reads its own folder.
Nothing needs copying anywhere else.
