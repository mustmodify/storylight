# Editing requirements: sliders, Auto, masking, AI editing

**Status:** draft requirements for JW to rule on, 2026-09-20 (Tech Lead).
**Sources:** web research (Lightroom, Capture One, DxO PhotoLab 9, Luminar
Neo, Photomator, Aftershoot, Imagen, darktable, RawTherapee); a read of
LightCraft at 662df66f
(github.com/storytold/lightcraft); and Storylight's own design docs. Adobe's
help pages refused direct fetches, so the Lightroom facts come from search
extracts and well-known tutorial sites.

JW, 2026-09-20: "Looks like we need requirements for AI editing, maybe
masking, autotone and sliders need work. Start by searching the web and
looking at lightcraft."

Each requirement is marked:

- **MUST**: every serious competitor has it, or Storylight is wrong without it.
- **SHOULD**: clearly worth it; most competitors have it.
- **LATER**: good, but behind the others.

Nothing here is decided until JW says so. Where an existing Storylight design
doc already holds a JW decision, it's quoted and the requirement follows it.

## 0. Order (JW's priorities so far)

JW's rough order (2026-09-12): "543, 604, 78. culling. Header buttons, command
pallet, Autotone, claude tools, export. HDR. ai editing. ... masking is
important." Then 172 (2026-09-20): "prioritize command pallet, hdr, claude
tools, culling", with #76 next (173).

So the editing work runs in this order: sliders (#543, #489), lens corrections
(#604), detail (#78), then Auto, then masking and AI editing. This doc covers
all four so they fit together, not so they're built together.

## 1. Sliders

**Today.** Develop has Warmth/Tint, Vibrance/Saturation, the six Light sliders
(Exposure, Contrast, Highlights, Shadows, Whites, Blacks), Texture, Clarity,
Dehaze, Encrisp, noise reduction, sharpening, a 4-region tone curve,
Straighten and Vignette. JW (#489, 2026-08-30): some sliders "don't work, or
need much more oomph". #543 calibrates the six everyday sliders against his
Lightroom exports, Blacks first. Sharpening and noise reduction were already
matched this way (pipeline.md "Calibrated against Lightroom").

**What's known about Lightroom (Process Version 2012 onwards).** Adobe doesn't
publish the maths. Russell Cottrell's measurements are the best outside
description:

- every slider adapts to the photo's own content;
- Exposure shifts the whole histogram, and Contrast stretches it from the
  middle;
- Highlights works mostly on the top half, Shadows on the bottom half;
- Whites and Blacks stretch the histogram from the opposite fixed end.

Texture is a medium-detail band (positive sits between Clarity and sharpening;
negative smooths skin). LightCraft's slider maths, an edge-aware Highlights and
Shadows on log-luminance, is in lightcraft-comparison.md §3. It's unchanged
since that read.

**What users complain about elsewhere.** Halos at horizons when Highlights is
pulled hard; muddy colour shifts in tools that work only on Lab lightness
(darktable's old shadows/highlights); Highlights and Shadows that only recover
in one direction (Capture One).

| # | Requirement | Mark |
|---|---|---|
| S1 | Highlights, Shadows, Whites and Blacks go both ways, -100 to +100. At -100, Highlights recovers a bright R5 sky about as far as Lightroom does, measured against JW's Lightroom exports (#543). | MUST |
| S2 | No halos at hard edges at ±100: an edge-aware base layer (a guided filter, as LightCraft does). | MUST |
| S3 | Tone moves keep hue and saturation: scale by a luminance ratio, not Lab lightness. | MUST |
| S4 | Whites and Blacks adapt to the photo's own white and black points. | MUST |
| S5 | Every slider is calibrated against a Lightroom export of the same frame at the same value, with the error reported (the #543 method). | MUST |
| S6 | Texture is a mid-frequency band whose negative values smooth skin; Clarity a lower band weighted to midtones; Dehaze adapts to the photo. | SHOULD |
| S7 | Precise handling: Shift for fine steps, type a value, scrub, double-click to reset. | SHOULD |
| S8 | Drag the histogram's five zones (Blacks, Shadows, Exposure, Highlights, Whites) to move those sliders, as Lightroom and now LightCraft do. | SHOULD |
| S9 | A process-version field in each edit, so slider maths can change without changing old edits. | LATER |

## 2. Auto

**Already decided (docs/design/auto-and-fix-it.md, JW 2026-08-09).**

- **Two buttons:** Auto (slider values out) and Fix it (a corrected picture,
  worked back into slider values).
- **Auto strength:** a slider scales the whole Auto result, and an edited
  value reads "edited [show auto]".
- **Per stack and per frame** (JW: "I want both options"). Per stack, so
  near-identical frames don't flicker against each other.
- **Expert spread:** under each slider, where the five FiveK experts would
  have put it, Expert C by default.
- **Training:** semantics-aware. Train on expert outputs, not Adobe's slider
  values.
- **Still open there:** the teacher model and its
  licence; FiveK's dataset terms.

**What others do.**

- **Lightroom Auto** sets eight sliders: Exposure, Contrast, Highlights,
  Shadows, Whites, Blacks, Saturation, Vibrance. It's a neural network trained
  on professionally edited photos (Adobe, 2017). White balance has its own
  Auto. Nothing official says it learns from the user.
- **Capture One** lets the user choose which tools Auto Adjust touches.
- **DxO Smart Lighting** weights the tone map by detected faces, with
  editable face boxes.
- **RawTherapee** and **darktable** auto from histogram percentiles.
- **LightCraft** (crates/pipeline/src/auto.rs:91-103):
  - Only Exposure depends on the photo: a fit of the scene's log-mean,
    -0.58 - 0.41 × mean(log2(Y/0.18)). The rest is a fixed recipe
    (Contrast +68, Highlights -66, Shadows +52, Vibrance +30).
  - It was fitted to Lightroom's Auto on 24 Sony raws. Held out, it lands
    6.4 dE76 from Lightroom, against 8.3 for the unedited photo. Sony only.

**A cheap first Auto is possible without any model.** Do as LightCraft did, on
JW's own files: fit Exposure (and then more sliders) from image statistics to
Lightroom's Auto on his R5 raws, and score it held-out in dE. That's a stage-1
Auto the FiveK-trained one can replace later, and it gives the Auto button,
strength, per-stack and per-frame behaviour something real to drive now.

| # | Requirement | Mark |
|---|---|---|
| A1 | One-click Auto writes ordinary slider values the user can edit, as one undo step (already decided). | MUST |
| A2 | Auto works on one frame or a whole stack; per stack, the frames get matching values so they don't flicker (already decided). | MUST |
| A3 | Auto white balance is its own button. | MUST |
| A4 | Stage 1: Exposure and the Light sliders fitted to Lightroom's Auto on JW's R5 raws, reported as held-out dE against Lightroom and against the unedited photo. | MUST |
| A5 | Exposure is weighted by faces or the subject when present (the face model already exists, crates/vision). | SHOULD |
| A6 | The user chooses which sliders Auto may touch (Capture One's way). This also settles the open "which sliders" question. | SHOULD |
| A7 | Auto strength and "edited [show auto]" (already decided). | SHOULD |
| A8 | Stage 2: the semantics-aware Auto trained on expert outputs (FiveK), once its terms are checked. | LATER |
| A9 | Expert spread under each slider (already decided; needs A8's data). | LATER |
| A10 | An Auto that learns JW's own style from his past edits (see §4). | LATER |

## 3. Masking

**Already decided or recommended.**

- masking.md §6 (recommendations, JW's call):
  - masks are a GPU pass writing a mask texture;
  - range masks first, drawn shapes second, AI last;
  - ellipse, linear gradient and brush cover Lightroom's four shapes;
  - masks are named and referential (ART's model);
  - masks persist in the catalog, not forced into XMP.
- masking-trial.md (AI recommendation, JW's call):
  - EfficientViT-Seg B1 (Apache-2.0, 19 MB) for sky, foliage, water and
    ground, with a sky colour key and a guided filter for edges;
  - BiRefNet lite (MIT) for the subject, on request;
  - Mask2Former as an optional large download;
  - a mask is computed when it's made, and stored as part of the edit.
- Sequencing (masking.md §7): mask substrate (#147), range masks (#149),
  drawn masks (#148), mask algebra (#150), persistence (#152), AI masks (#151,
  behind the model runtime #80).

**What others offer.**

- **Lightroom:**
  - automatic: Subject, Sky, Background, Objects, People, Landscape;
  - manual: Brush, Linear and Radial Gradient, and Range (luminance, colour,
    depth);
  - people parts: face and body skin, eyebrows, eyes, lips, teeth, hair,
    clothes;
  - landscape classes: sky, snow, architecture, vegetation, water, ground,
    mountains;
  - masks combine by add, subtract and intersect;
  - AI masks rebuild when a preset or synced edit is applied.
- **Capture One:** subject, background, people and clothes.
- **DxO PhotoLab 9:** click, box or type AI masks; noise reduction and
  sharpening per mask.

**LightCraft's mask model is worth copying**
(crates/develop/src/settings.rs:824-1036, crates/pipeline/src/masks.rs:154-194):

- A mask has a name, invert, Amount, Refine Edges, ordered components and a
  local slider set.
- Each component is Add (max), Subtract (a·(1-c)) or Intersect (a·c), with
  its own invert.
- Refine Edges is a guided filter on the photo's luminance.
- Local sliders are added to the global ones, weighted by each mask's alpha,
  in the single per-pixel stage. That fits our one shader plus a storage
  buffer.
- An AI mask stores its computed segmentation (288² logits, 10-30 KB), so
  renders and exports never need the model.

Its Sky and Subject without a model are weak heuristics: skip those.

**Settled (JW 178 left it to the Tech Lead):** computed masks; masking.md rec 5 now says so. It used to say AI masks become ordinary
vector shapes. masking-trial.md and LightCraft both store the computed mask
instead, because vectorising hair and foliage loses too much. The second has
the evidence; rec 5 should change.

**JW's order (177, 2026-09-20):** "range (i often use sky / inverted sky),
gradient, radial gradient, plants / object". Masking's timing is still in
"everything else" (board 424). Rows keep their numbers; build them in this order:

1. The substrate every mask needs: the mask texture, combine and invert, Amount,
   local sliders (M3, M4; masking.md #147, #150).
2. Range masks by luminance and colour (M1), and **Sky with its inverse**, which
   JW uses often (M6's sky part). Sky needs a model: the trialled
   EfficientViT-Seg B1 (19 MB, Apache-2.0) plus the sky colour key and a guided
   filter (masking-trial.md). So the model runtime (#80) and the opt-in model
   download (E1) come forward to here, ahead of every other AI mask. Refine
   Edges (M5) comes with it, since the sky edge needs it.
3. Linear gradient (M2's gradient).
4. Radial gradient (M2's radial).
5. Plants and objects: landscape classes such as vegetation (M10), click-to-mask
   objects (M9), and Subject (M6's subject part).
6. Not named by JW, so after these: brush (M2's brush), stored AI masks rebuilt
   on presets (M12), people parts (M11), depth (M13). M7 (store the computed
   mask) and M14 (a Claude tool per mask) apply from step 2 on.

This keeps masking.md rec 2's order (range first, drawn shapes next, AI
last), except that Sky moves up to the first step.

| # | Requirement | Mark |
|---|---|---|
| M1 | Range masks by luminance and by colour. | MUST |
| M2 | Brush (size, feather, flow, edge-aware auto-mask), linear gradient, radial gradient. | MUST |
| M3 | Masks combine: ordered components with Add, Subtract and Intersect, per-component and per-mask invert, and an Amount per mask. | MUST |
| M4 | Each mask carries local sliders, at least: Exposure, Contrast, Highlights, Shadows, Whites, Blacks, Temp, Tint, Texture, Clarity, Dehaze, Saturation, sharpening, noise. | MUST |
| M5 | Refine Edges snaps a mask to the photo's edges (a guided filter). | MUST |
| M6 | AI masks for Subject, Sky and Background (background is the inverted subject). | MUST |
| M7 | An AI mask stores its computed segmentation with the model's id and hash, so renders and exports never need the model (replaces masking.md rec 5). | MUST |
| M8 | Masks are named and reusable, persisted in the catalog (already recommended). | SHOULD |
| M9 | Objects: click or draw a box to mask one thing. SAM 2.1 hiera-tiny (Apache-2.0, about 111 MB ONNX) or EfficientViT-SAM (Apache-2.0). Not SAM 3: its licence fails Storylight's GPL-compatible rule. | SHOULD |
| M10 | Landscape classes (sky, vegetation, water, ground, ...): the EfficientViT-Seg route already trialled. JW, 2026-09-20, rejecting a special "dappled light" tool: "If we need 'landscape detection' or some landscape-specific detection, I'll use that all year so sure. :P" Year-round value, so it goes with step 2's Sky, sharing its model (one segmentation gives sky, vegetation, water and ground at once). | SHOULD |
| M11 | People parts (skin, eyes, lips, hair, clothes), choosing which person. No clean-licence model was found; the face-parsing model's training data is non-commercial. | SHOULD |
| M12 | AI masks rebuild when a preset or a synced edit is applied to another photo. | SHOULD |
| M13 | Depth range mask from an AI depth map (Depth Anything V2 Small, Apache-2.0, 50 MB fp16), and Lens Blur from it. | LATER |
| M14 | Every masking feature gets its Claude tool in the same change that builds it, through the same registry (a command with an `mcp` entry, so command_run reaches it). JW, 2026-09-20, on Claude tools (174): "and probably masking". Todo #623. | MUST |

## 4. AI editing

**What others do.**

- **Lightroom:** Adaptive presets (a saved look that builds AI masks on each
  photo, Amount 0-200), Denoise, Distraction Removal, Generative Remove
  (cloud, Firefly), Lens Blur, Point Color, Adaptive Color profiles, and
  Assisted Culling (early access: focus, eyes open).
- **Capture One:** AI masks, AI Eraser, and Smart Adjustments, which match
  exposure and white balance to a reference photo, guided by faces.
- **DxO:** DeepPRIME, a joint denoise and demosaic network.
- **Photomator:** ML Enhance runs on the device, with each part switchable.
- **Aftershoot and Imagen** learn a photographer's style from past edits.
  Aftershoot needs 2,500 edited photos and Imagen 3,000 or more; only edit
  settings are uploaded, and training takes about a day.
- **LightCraft:** raw denoise with RawNIND (GPL-3.0, 31 MB ONNX, 0.58 s for
  24 MP on a GPU), mixed in by an Amount, cached by content and model, and
  export refuses rather than silently skipping it. No auto edits, no style
  learning.

**What Storylight already has toward it.** Fix it (decided shape, needs the
model runtime #80), the face model, the semantic tags, the analysis pass, and
Claude working through the MCP tools (#623). JW (174, 2026-09-20): Claude tools cover culling, editing, measuring "and probably masking"; each editing feature here gets its Claude tool as it's built (M14 for masks).

| # | Requirement | Mark |
|---|---|---|
| E1 | Every AI model is an opt-in download: licence shown first, resumable, mirrors, SHA-256 checked, nothing large bundled. Exception (Tech Lead, 2026-09-26): small default models with permissive licences ship with the app, sha256-checked at build time; today that's the EfficientViT-Seg B1 pair (2 x 19 MB, Apache-2.0) behind Sky and inverted sky, which JW uses all the time. It lives under Settings > Integrations ("download AI models", JW #615). | MUST |
| E2 | Every model's licence passes Storylight's GPL-compatible rule before it's offered. | MUST |
| E0 | Phase 1 (JW 176): classical noise reduction that holds up on JW's high-ISO shots. Luminance and Color calibrated against his Lightroom on high-ISO frames (_T1A7296; _T1A4849-2 at ISO 10000), and applied at 100% as well as at fit view. Todo #78. | MUST |
| E0b | Noise reduction is more intuitive than Lightroom's Denoise, though not necessarily simpler (JW, 2026-09-20: "I find lightroom's denoise thing confusing so it doesn't have to be simpler, but does have to be more intuitive"). It covers both phase 1's sliders (#78) and phase 2's AI (E3). What confuses in Lightroom (planner's reading, for JW to confirm): two separate places (Denoise… in a dialog that writes a new DNG, and the Detail panel's Luminance/Detail/Contrast and Color/Detail/Smoothness sliders), no clear say on how they combine, a small preview, and slider names that don't say what they do. Proposals, not decided: one place for all noise controls; non-destructive (never a new file); a live before/after at 100% on the part of the photo you pick; names that say what changes; AI as a choice inside the same control, not a second dialog. Its place in the order comes from JW. | MUST |
| E3 | Phase 2 (JW 176: "If we can use context awareness that would probably be great maybe as phase 2?"): AI raw denoise, a non-destructive Amount, cached by content, model and version; export never silently leaves it out. RawNIND (GPL-3.0) is the first candidate. After E0. | SHOULD |
| E4 | Match a stack to one reference frame for exposure and white balance (Capture One's Smart Adjustments). It fits Storylight's stacks. | SHOULD |
| E5 | Adaptive presets: a saved look that carries AI masks, rebuilt per photo, with an Amount 0-200 (needs M6/M7/M12). | SHOULD |
| E6 | Fix it (decided shape; needs #80 and a teacher model with a usable licence). | LATER |
| E7 | Learn JW's own style from his edits. Competitors need 2,500-3,000 edited photos, so first count how many edited photos JW's catalog and his Lightroom sidecars hold. Its one place is #864 (JW 2026-11-07): an ML Auto, if built, is a method choice on Develop's Auto card, not a separate button, and the record of what he changes after Auto is what it learns from. | LATER |
| E8 | Remove distractions (people, reflections) and generative remove. Adobe's is cloud-only; no local, open-licence route was found. | LATER |

## 5. Questions for JW, one at a time

These go through the Code Reviewer's numbers, one per turn, when JW wants to
talk about editing:

1. ~~Stage-1 Auto (A4): fit it to Lightroom's Auto on your R5 raws first, before
   any model?~~ **Answered 2026-09-20:** "yes. Can we use lightcraft's settings
   also?" Yes: LightCraft's Auto (MIT/Apache) is the starting point and baseline,
   mapped to our sliders, then refitted on JW's set. Plan in todo #71.
2. ~~Masking order: range masks first (masking.md rec 2), or a brush first?~~
   **Answered 2026-09-20 (177):** "range (i often use sky / inverted sky),
   gradient, radial gradient, plants / object". The order is in §3, "JW's order".
3. ~~AI masks are stored as computed masks, not turned into shapes (M7)?~~
   **Answered 2026-09-20 (178):** "determine what works best I'm not qualified
   to answer". Tech Lead's decision: computed masks, as M7 says. masking.md
   rec 5 is rewritten to match, with the reasons and what would reverse it.
4. ~~Which Auto sliders you want (A6 settles it per user, or pick a default
   set)?~~ **Answered 2026-09-26:** asked "should ours change colour too
   (Vibrance and Saturation), like Lightroom's, or only brightness and
   contrast?": "Yes! Works very well. I don't always stop at auto, but it's
   typically a very helpful start." The default set is Lightroom's: the Light
   sliders plus Vibrance and Saturation. White balance stays its own button
   (A3). A6's per-user choice can still come later.
5. ~~AI denoise (E3): wanted, and where in the order?~~ **Answered 2026-09-20 (176):**
   "i definitely end up taking high-iso shots see
   C:\Users\jw\storylight-wt\_pictures\lr-export\_T1A7296*.jpg so good noise
   reduction is important. If we can use context awareness that would probably be
   great maybe as phase 2?" Phase 1 is classical noise reduction calibrated
   against his Lightroom (E0, #78); phase 2 is AI denoise (E3).
6. Style learning (E7): worth counting your edited photos now?

## 6. Stale doc found on the way

masking.md §5 says Develop is "half-resolution and fit-view only". Develop
now demosaics a full-resolution window at 100% (Malvar-He-Cutler,
demosaic_full_cs). Fix it when masking.md is next touched; #76 may replace
the method with RCD.
