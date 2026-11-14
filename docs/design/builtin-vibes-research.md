# Built-in vibes: what Lightroom and LightCraft ship, and what we could do (#828)

**Status:** research note, 2026-11-08 (Dev-3). Read only: nothing was built. The CONDITION in #828 (a real sense of what the presets are) is met,
from both sources. Numbers below were counted by script over the files; the scripts are not kept (they are one-off).

## 1. Lightroom Classic (this machine, `Resources/Settings`)

468 preset files (XMP) in 49 folders, besides the profiles (58 Adobe ones, plus several hundred camera-specific ones) and 9 LUTs.

| Family | Folders | Presets |
|---|---|---|
| `Adobe/Presets`: B&W 10, Color 6, Creative 13, Curve 5, Defaults 10, Grain 4, Optics 3, Portraits 13, Sharpening 4, Vignetting 4 | 10 | 72 |
| `Classic`: B&W Filter 8, B&W 7, B&W Toned 10, Color 9, Effects 7, General 6, Video 6 | 7 | 53 |
| `Premium`: Adaptive (Blur Background 13, Landscape 8, Portrait 12, Sky 9, Subject 9), Portraits by skin tone (6 folders), Seasons (4), Style (Cinematic, Film, Futuristic, Glow, Vintage, B&W ...), Subject (Concerts, Food, Landscape, Lifestyle, Travel, Urban), Auto+ Retro, Video | 32 | 343 |

How they are built. A preset is a list of the sliders it moves; the rest are left alone. What it moves, over the 468:

| Moves | Presets | Do we have it? |
|---|---|---|
| Light and presence sliders only (Exposure to Saturation, Texture, Clarity, Dehaze, Vibrance), vignette, sharpen / noise | 24 (5 %) | yes |
| A camera profile or look (Adobe Color / Monochrome / Vivid ...) | 246 (52 %) | profiles yes; LUT looks no |
| HSL: hue, saturation, luminance per colour (8 colours) | 243 (51 %) | **no** |
| Colour grading / split toning (shadows, midtones, highlights) | 265 (56 %) | **no** |
| A point tone curve | 138 (29 %) | no (we have the parametric four) |
| Grain | 78 (16 %) | no |
| B&W channel mixer | 77 (16 %) | no |
| Local masks (the Adaptive: Sky, Subject, Portrait, Landscape) | 38 (8 %) | masks yes, the local settings partly |
| Parametric curve | 62 (13 %) | yes |

So only 5 % of what Lightroom ships can be said in the sliders Storylight has. The ones that can are the plain ones: Adobe's six **Color**
presets (Bright, High Contrast, High Contrast & Detail, Matte, Natural, Vivid), five of the **Creative** ones (Aged Photo, Cool Light,
Desaturated Contrast, Red Lift Matte, Soft Mist), the Sharpening four, and a few of the Classic Video and General ones. A typical one moves
6 to 7 sliders. Their sizes are modest: Contrast median 25 (max 75), Whites and Blacks median 20, Clarity median 11, Texture median 10,
Vibrance median 15, Saturation median 10, Exposure median 0.2 EV.

What they are named for: an effect or a mood (Matte, Soft Mist, Aged Photo, Cool Shadows & Warm Highlights), a subject (Landscape, Food, Concerts,
Urban), a season, a skin tone (Light / Medium / Deep Skin with Warm / Cool / Orange / Red / Yellow variants), a film or era. Most are numbered
(`PB01`..`PB12`, `Autumn01`) with no description: you only learn what one does by applying it. Every one has an Amount (0 to 200).

Adobe's preset files are Adobe's content. We can learn what kinds there are and how big the moves are; we must not copy their names with their
values, or the LUTs.

## 2. LightCraft (the clone in `.research/lightcraft`, MIT OR Apache-2.0)

41 built-in presets in 10 groups (Landscape 8, Color 5, Portrait 5, Seasons 4, Urban 4, B&W 3, Film 3, Food 3, Vintage 3, Style 2), written by hand
as partial settings JSON (`crates/engine/src/presets.rs`, `builtin()`): for example "Soft Pastel" is contrast -25, highlights -30, shadows +35,
blacks +20, saturation -18, vibrance +10 and a shadow lift on the curve; "Teal & Orange" is a colour-grading split plus vibrance 12. Applying
takes an Amount (0 to 200 %) that scales every number between the photo's current value and the preset's. It can also import other editors'
presets (Lightroom XMP and lrtemplate, Luminar looks, zips, a photo's embedded edits) and lists what it could not carry over. No previews:
the names are the only guide. Its presets are absolute slider values, as Adobe's are.

## 3. What we could do better

1. **A vibe is a look, so a built-in one can be applied to a photo in any light.** Adobe's and LightCraft's built-ins are fixed numbers: "Matte" is
   Blacks -25 whatever the photo. Our vibe stores the look and solves per photo (`vibes-match-the-look.md`). A built-in vibe could be defined by
   what it does to the picture (lift the blacks by this much of the tonal range, desaturate by this share) and be solved to each photo.
2. **Show them on the photo.** Neither shows what a preset will do until you apply it. The look browser (#791) can show each built-in vibe on the
   open photo, or a stack's first photo, as a row of small renders.
3. **Say what each does**, in a line, and group by intent (Moody, Bright and airy, Matte, Film, Black and white, Golden hour), not by number.
4. **One Strength for all** (we have it, 0 to 100), and the same undo step for a stack.
5. **Adaptive built-ins that use our AI masks** (Sky, Subject, Person): "Blue Hour", "Pop the subject". We have the masks; Lightroom's 47 adaptive
   presets are the model.

## 4. What stops us: what Develop has no controls for

HSL (51 % of Lightroom's), colour grading (56 %), a point curve (29 %), grain (16 %) and a B&W mixer (16 %) are what most of the shipped styles are made of. With the
sliders we have, a built-in set is limited to tone, presence, white balance, vignette and sharpening: enough for about 15 to 20 honest looks
(Natural, Vivid, Bright, High Contrast, Matte, Soft Mist, Aged, Cool Light, Flat, Moody, Bright and Airy, Crisp Landscape, Warm and Cool), not the cinematic, film or seasonal ones.

## 5. Proposal (for the Tech Lead; nothing is built)

1. **Slice 1: about 15 built-in vibes in our own words**, by intent, from the sliders we have, in a "Built-in" group of the Vibes card; they cannot be
   deleted; Strength and the one undo step as for any vibe. Our numbers, our names (not Adobe's), sized like the ones above (contrast 10 to 40, whites and blacks about 20,
   vibrance about 15, saturation about 10, clarity about 10). JW picks by eye, so slice 1 includes the preview row (#791) so he can.
2. **Before more**, a decision of JW's, not ours to take: do we add HSL and colour grading to Develop? That is the big prerequisite for the
   bulk of the 468 (and is useful on its own). The built-in set grows with it: a "Warm and cool" split, "Teal and orange", the seasons, the
   skin-tone ones. B&W (mixer) and grain are smaller, separate.
3. **Slice 3: adaptive built-ins** from our AI masks, once the local adjustments inside a mask cover what they need.
4. **Optional: import** Lightroom XMP presets a user already owns (LightCraft does), listing what could not be carried over.

Questions: none for JW yet, except the one in 2 (whether to add HSL and colour grading). The first slice does not wait for it.
