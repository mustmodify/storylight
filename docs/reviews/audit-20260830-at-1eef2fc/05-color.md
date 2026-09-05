## Colour science and the default look (COL)

This area covers the colour path from raw to screen: camera matrices and DCP profiles (`color.rs`, `dcp.rs`), the shared demosaic/develop shaders, the measured default look (`base_tone.rs`), the Basic-panel edit maths in `pipeline_common.wgsl`, and the calibration examples. The default path (Adobe Standard plus the default look) holds up. The non-default Camera Matching profiles do not: they run their chain in the wrong order, index their look tables on the wrong value scale, and bake their tone curve in before the user's edits. Two common sliders also have broken ends. Fix these first: **COL-1** and **COL-2**, which together make every R5 Camera Matching render differ from Lightroom; **COL-7**, where Contrast -100 turns the photo flat grey; and **COL-5**, where Dehaze +50 crushes everything below mid-grey to black. Comments and docs on this path have drifted a lot (COL-3, COL-10).

### MED

**COL-1 · DCP taste chain applies the profile tone curve per channel and before the look table; the DNG spec/SDK apply the look table first, then a hue-preserving RGB tone** — correctness · CONFIRMED · found by S06, U05, U04 (×3)
- **Where:** `crates/pipeline/src/dcp.rs:395` (Look::apply 392-400), `crates/pipeline/src/dcp.rs:336-345` (Dcp::render), `crates/pipeline/src/shaders/demosaic.wgsl:311-315`, docs asserting the wrong order at `dcp.rs:210-212`, `dcp.rs:319-320`, `demosaic.wgsl:16`; the existing hue-preserving helper is at `crates/pipeline/src/acr3_curve.rs:153-190`
- **What:** The chain runs hue/sat map, then the profile tone curve on R, G and B separately, then the look table. The DNG spec puts the look table before any tone curve. The SDK applies the curve with RefBaselineRGBTone, which keeps hue, and the repo already has that as `acr3_curve::rgb_tone`. The field doc states the wrong order as Adobe's.
- **Scenario:** Pick Camera Standard or Landscape on an R5 raw. A saturated orange such as ProPhoto (0.6, 0.3, 0.1) goes through the S-curve channel by channel, so its hue shifts and its saturation rises compared with Lightroom. The look table is then indexed on post-curve HSV and reads the wrong cells. Every R5 Camera Matching profile (Faithful, Landscape, Monochrome, Neutral, Portrait, Standard) has both a tone curve and a 90x16x16 look table, so all of them are affected.
- **Fix (recommendation):** Reorder to hue/sat map -> look table -> tone curve, apply the curve with `rgb_tone` (and a WGSL twin, as `pipeline_common.wgsl` already has for base_tone), fix the docs, and keep `gpu_matches_cpu_through_an_adobe_profile` as the parity guard (see COL-4: today it does not cover the curve).
- **Verifier:** Confirmed the order in all three places. No DECISIONS entry chooses per-channel. A read-only scan of installed profiles found the curve plus look table on every R5 Camera Matching profile. Adobe Standard (no curve) is unaffected; kept at MED because the default is Adobe Standard.

**COL-2 · ProfileHueSatMapEncoding / ProfileLookTableEncoding are ignored, so 3D tables with sRGB encoding are indexed on linear value** — correctness · CONFIRMED · found by U05, U04 (×2)
- **Where:** `crates/pipeline/src/dcp.rs:489` (read() 489-505, 522-525), `crates/pipeline/src/dcp.rs:106-112` (Table::sample value axis), `crates/pipeline/src/shaders/demosaic.wgsl:135-139`
- **What:** `read()` parses table dims and data but not tags 51107/51108 (0 = linear, 1 = sRGB). When the encoding is 1 and the table has more than one value division, the SDK sRGB-encodes the value before indexing. Storylight always indexes on linear value.
- **Scenario:** A midtone at linear 0.18 indexes the value axis at 18% of its range instead of about 46%, so midtones and shadows get the table's darker-row hue/sat/value scales: a quiet colour and brightness mismatch against Lightroom. COL-1 compounds this, because the value is also taken after the curve.
- **Fix (recommendation):** Read both encoding tags into `Table` (e.g. `srgb_value: bool`), encode v before indexing in `Table::sample` and `sample_table` (WGSL), and test against a real profile that sets the tag.
- **Verifier:** A read-only scan turned the original hypothesis into a fact: all 18 Canon R5 / R5 C / R5 Mark II Camera Matching profiles set 51108 = 1 with 16 value divisions, as do about 2,516 profiles across the install. R5 Adobe Standard's look table has no tag (linear), so the default profile is correct.

**COL-3 · Stale or wrong code comments on the colour path (default profile, histogram crop, missing names)** — docs-drift · CONFIRMED · found by U05, S06 (×2)
- **Where:** `crates/pipeline/src/lib.rs:1802`, `lib.rs:1807-1817`, `lib.rs:2400-2403`, `lib.rs:2542-2547`, `crates/pipeline/src/color.rs:23-24`, `color.rs:48-51`, `color.rs:66-67`, `color.rs:123-126`, `color.rs:319-322`, `crates/pipeline/src/base_tone.rs:39-40`, `base_tone.rs:76`, `crates/pipeline/src/shaders/pipeline_common.wgsl:3`, `pipeline_common.wgsl:32-34`, `pipeline_common.wgsl:125`, `crates/pipeline/src/shaders/display.wgsl:5`, `crates/pipeline/src/acr3_curve.rs:1-4`
- **What:** Several comments are wrong. `load_image` / `load_image_with` / `decode_raw` say None means the camera's own profile; it means Adobe Standard. A stray "Placeholder until the WGSL demosaic lands" doc sits on `exif_orientation`. `write_params` says the histogram ignores the crop; it does not. `color.rs` says DCP reading is TODO #123, but `dcp.rs` exists. `CAMERA_NEUTRAL` is called "the default profile". `base_tone.rs` and the WGSL point at a nonexistent `base_tone_rgb` and `pipeline.rs`. The `geom.w` comment covers only bits 0-2 although bits 3-5 are used. `acr3_curve.rs` claims to be what Lightroom applies. `base_tone` calls its matrix Bradford-adapted while `dcp.rs` says Adobe's is deliberately not Bradford. The R5 test matrices are said to come from rawler's `r5.toml`, but its D65 row appears to differ.
- **Scenario:** A caller (MCP render, slcli) passes None expecting camera-neutral and gets Adobe Standard plus the default look. A reader trusting the `geom.w` comment could reuse bit 5 and switch the default look off by accident.
- **Fix (recommendation):** Rewrite the comments to describe current behaviour. Move `rgb_tone` and the shared ProPhoto/sRGB matrices into one module used by base_tone, dcp and the examples, and move `ACR3_DEFAULT` into the examples.
- **Verifier:** Checked the None -> DEFAULT_PROFILE mapping (`lib.rs:1879`), the histogram crop (`histogram.wgsl:9`), the placeholder doc, the TODO #123 claim, and the `base_tone_rgb` / `pipeline.rs` references. The `r5.toml` values were not checked.

**COL-4 · The 'Adobe profile' parity test never exercises the DCP tone curve it claims to cover; its look assert cannot fail** — test-gap · CONFIRMED · found by U03
- **Where:** `crates/pipeline/src/lib.rs:4441` (also 4461, 4470, 3042, 528), `crates/pipeline/src/dcp.rs:351-367`, `dcp.rs:570`
- **What:** The test doc claims coverage of the "matrix, hue/sat map, tone curve and look table", but the test uses Adobe Standard, which has no tone curve, so the shader's curve lookup has no GPU/CPU parity check anywhere. `assert!(profile.look.is_some())` is always true once `from_dcp` succeeds. The fallback `profiles.values().next()` takes a random HashMap entry, and `for_camera` waits on the full profile index when `adobe_standard_direct` would do.
- **Scenario:** A change to the WGSL tone-curve lookup makes Camera Standard render differently in the viewport than in slcli/export, and every parity test still passes.
- **Fix (recommendation):** Run the parity check over every profile `for_camera` returns, or at least over one with a tone curve (assert `tone_curve.is_some()` for it). Delete the tautological assert, pick profiles in sorted order, and make the doc name what is actually covered.
- **Verifier:** No test renders a curve-bearing profile on the GPU, and the other parity tests use camera_neutral. The assert cannot fail (`color.rs:102-108`, `dcp.rs:351-352`). Test and doc gap only; no user bug.

**COL-5 · Dehaze subtracts a fixed linear veil: +50 maps everything at or below mid-grey to pure black** — correctness · CONFIRMED · found by U04
- **Where:** `crates/pipeline/src/shaders/pipeline_common.wgsl:203` (201-208)
- **What:** Global Dehaze subtracts a constant `airlight * 0.4` in scene-linear units, which is far larger than the haze floor of most photos, so the slider crushes the image instead of clearing haze.
- **Scenario:** Dehaze +50 gives veil 0.2, so `col = (col - (0.18, 0.184, 0.194)) / 0.8`, then `max(col, 0)`. Every channel at or below linear 0.18 (middle grey) becomes 0. At +100 the cut-off is linear 0.36 (about 63% encoded). On a normal photo the lower half of the tones goes black. Lightroom's Dehaze +50 darkens but does not zero mid-grey.
- **Fix (recommendation):** Estimate the veil from the image (e.g. the LOD-6 dark channel, as `dehaze_adaptive` does) or scale the subtraction by the local dark channel. Compare with a Lightroom export at +50.
- **Verifier:** Confirmed the arithmetic in linear space, before `display_encode`. The slider range is -100..100 /100 (`main.rs:879,890`, `develop.js:88`). The local-contrast multiply cannot lift zero. Raised to MED because the slider is common and the effect is visible.

**COL-6 · Basic-panel sliders act in a different space depending on the profile (tone curve baked before Exposure/WB)** — sequencing · CONFIRMED · found by S06
- **Where:** `crates/pipeline/src/shaders/pipeline_common.wgsl:270`, `crates/pipeline/src/shaders/demosaic.wgsl:306-317`, `crates/pipeline/src/lib.rs:1896-1900`, `pipeline_common.wgsl:360-366`, `docs/architecture/pipeline.md:207-210`
- **What:** For Adobe Standard and Camera neutral, edits run on scene-linear data and the default look rolls off highlights at the end. For a DCP with its own ProfileToneCurve, the demosaic bakes that curve and the look table into the working image, so WB, Exposure, Highlights/Shadows, Contrast and Texture/Dehaze run on display-referred values, and `display_encode` only clamps. Lightroom applies exposure before the profile curve. The profile's BaselineExposureOffset is parsed but never applied in rendering.
- **Scenario:** Same photo, Exposure +1. Under Adobe Standard the highlights roll smoothly into white. Under Camera Standard the tone-mapped values are doubled and hard-clipped, so skies blow out. Highlights/Shadows thresholds also land on different tones per profile, so slider settings change meaning when the user switches profile.
- **Fix (recommendation):** Keep the working image scene-linear for every profile: move the profile's look table and tone curve to the display stage after the edits (as base_tone is now), and apply BaselineExposureOffset there. This pairs naturally with COL-1.
- **Verifier:** Confirmed: the curve and look table run inside `develop()` before `graded_color`, `gets_base_look` is false for curve profiles, `dcp.rs:416-422` passes values above 1 through, and `baseline_exposure_offset` is read only by `examples/default_look.rs`. DECISIONS 2026-08-29 picks which curve a profile gets, not where it sits. Affects only non-default profiles.

**COL-7 · Contrast -100 turns the whole photo flat mid-grey (pow exponent k = 1 + contrast reaches 0)** — correctness · CONFIRMED · found by U04
- **Where:** `crates/pipeline/src/shaders/pipeline_common.wgsl:275` (275-278), `app/src-tauri/src/main.rs:881`, `crates/catalog/src/xmp.rs:419`
- **What:** Contrast is a per-channel power curve about 0.18 with exponent `1 + contrast`, and contrast spans -1..1 with no clamp. At the bottom of the slider the exponent is 0, which maps every pixel to the pivot.
- **Scenario:** Contrast at -100 gives k = 0, so every pixel and channel becomes 0.18 and the photo is a uniform grey frame (only Texture/Clarity/Dehaze modulation, vignette and grain remain). At -90, k = 0.1, which is already nearly flat. In Lightroom, -100 lowers contrast but the picture stays clearly visible.
- **Fix (recommendation):** Use an exponent that cannot reach 0 (e.g. `exp2(contrast * c0)` or `1 + 0.5 * contrast`) or an S-curve, tuned against Lightroom exports at ±50 and ±100.
- **Verifier:** Confirmed the slider path (`develop.js:75` -100..100, `main.rs:881` /100, `lib.rs:2446` no clamp). The sidecar part of the original scenario does not hold: `crs:Contrast2012` is never applied to an edit (`crs_params` has no caller outside `xmp.rs`).

### LOW

**COL-10 · History narrated in comments and docs: dated incidents, 'used to', 'previous derivation', 'first version of this test'** — comment-rule · CONFIRMED · found by S06, U05 (×2)
- **Where:** `crates/pipeline/src/dcp.rs:561` (555-569, 589-594, 626-628, 666-671, 44-45, 715, 783-784, 803), `crates/pipeline/src/color.rs:9-12`, `color.rs:18-19`, `color.rs:26`, `color.rs:57-58`, `color.rs:338-340`, `crates/pipeline/src/lib.rs:487-489`, `lib.rs:2674-2679`, `app/src-tauri/src/main.rs:579-583`, `main.rs:682-683`, `crates/pipeline/src/shaders/histogram.wgsl:12`, `docs/architecture/pipeline.md:160-162`, `pipeline.md:205-207`
- **What:** These passages narrate past incidents ("a ~70 s first-open freeze on 2026-08-16", "since 2026-08-23"), earlier designs and earlier test versions, which the project's comment rule forbids. `for_camera`'s doc also starts with two different summary lines left over from a merge.
- **Scenario:** `dcp.rs:565` "Doing that on *every* open_image was the bulk of a ~70 s first-open freeze on 2026-08-16" is history; the current fact is only "the scan runs once per process, cached across launches".
- **Fix (recommendation):** Cut each passage to the current invariant and its reason (e.g. "never on the open path: an open must not wait on a chore"), move the narratives to commit messages or TODO-done, and delete the duplicate summary line at `dcp.rs:555-558`.
- **Verifier:** Confirmed the stacked summary lines and the freeze narrative in `dcp.rs:555-569`, and the history in `color.rs:9-12` and `57-58`.

**COL-11 · Non-raw opens drop ICC profiles and 16-bit precision** — correctness · CONFIRMED · found by U02, S05 (×2)
- **Where:** `crates/pipeline/src/lib.rs:2108` (2114-2124), `docs/app.md:290-293`
- **What:** `load_rgb_image` calls `image::open(...).into_rgba8()` and assumes sRGB. Embedded ICC profiles (Display P3 on iPhone JPEGs, Adobe RGB or ProPhoto on exported TIFFs) are ignored, and 16-bit TIFF/PNG input is cut to 8 bits before it becomes the f16 working image.
- **Scenario:** An iPhone P3 JPEG opens less saturated than in Photos. A 16-bit ProPhoto TIFF opens with wrong colours, and its smooth sky bands once Exposure +2 or Shadows +80 is applied.
- **Fix (recommendation):** Keep 16-bit input at 16 bits (`into_rgba16`/`into_rgba32f`) and convert through the embedded ICC to linear sRGB, or at least handle P3 and Adobe RGB. Do it in the off-thread decode suggested for JPEG performance.
- **Verifier:** Confirmed the `into_rgba8()` and fixed sRGB-to-linear step; impact limited to non-raw opens.

**COL-13 · color_ab claims it shows what Develop shows, but it uses the camera matrix with a 2.2 gamma; Develop uses Adobe Standard, the base look and the sRGB curve** — docs-drift · CONFIRMED · found by U37
- **Where:** `crates/pipeline/examples/color_ab.rs:6` (13-16), `crates/pipeline/examples/dcp_ab.rs:7`, `crates/pipeline/src/shaders/pipeline_common.wgsl:360-366`, `crates/pipeline/src/lib.rs:1859-1904`, `docs/design/color-profiles.md:158`
- **What:** The header says "what this shows is what Develop shows" and `encode` claims to match display.wgsl's gamma. Develop now ends with `display_encode` (base tone in ProPhoto, then the sRGB transfer), and its default profile is Adobe Standard. `dcp_ab` uses the same 2.2 encode.
- **Scenario:** A builder judges a camera_neutral change by color_ab's right pane. That pane has no base look (mids about a stop darker, hard-clipped highlights) and a different transfer curve, so the A/B leads to wrong conclusions about what users see.
- **Fix (recommendation):** Encode both panes with `base_tone::apply` then `base_tone::srgb_encode`, or drop the "what Develop shows" claim.
- **Verifier:** Confirmed the 2.2 encode in both examples and the different Develop path (`lib.rs:1879`).

**COL-14 · dcp_ab compares against a fixed DCP slot 0 (normally tungsten), not the light-blended profile the app uses** — correctness · CONFIRMED · found by U37
- **Where:** `crates/pipeline/examples/dcp_ab.rs:32` (also 29), `crates/pipeline/examples/default_look.rs:112`, `crates/pipeline/src/color.rs:113-118`, `crates/pipeline/src/dcp.rs:282-291`, `dcp.rs:790`
- **What:** `dcp_ab` builds the Adobe side with `from_dcp(&d, 0)`, and Adobe profiles put Standard A (tungsten) in slot 0. The app blends both calibrations with `from_dcp_for_light(d, daylight_weight(raw))`. `default_look` hard-codes slot 1. `lr_calibrate` already does it the app's way.
- **Scenario:** On a daylight R5 frame, dcp_ab's "worst cell difference" and per-probe deltas compare our daylight-fitted matrix with Adobe's tungsten one, so they overstate the difference, and the right-hand image is not what Develop renders.
- **Fix (recommendation):** Use `ColorProfile::from_dcp_for_light(&d, color::daylight_weight(&raw))` in dcp_ab and default_look and print the blend weight; keep a fixed slot only behind a flag.
- **Verifier:** Confirmed slot 0 / slot 1 usage, the app and lr_calibrate (`lr_calibrate.rs:115`) using the blend, and the fixture's slot order.

**COL-15 · Colour examples re-declare matrices, curves and constants the crate already exports** — refactor · CONFIRMED · found by U37
- **Where:** `crates/pipeline/examples/lr_calibrate.rs:16` (21-36, 45-62, 114), `crates/pipeline/examples/default_look.rs:17-67`, `default_look.rs:103`, `crates/pipeline/examples/dcp_ab.rs:7`, `dcp_ab.rs:22`, `dcp_ab.rs:49-60`, `crates/pipeline/examples/color_ab.rs:13-58`, `crates/pipeline/src/base_tone.rs:41-52`, `base_tone.rs:83-91`
- **What:** `base_tone.rs` exports the ProPhoto/sRGB matrices and `srgb_encode`, yet lr_calibrate and default_look keep private copies (default_look even inverts its own by hand). `ramp()`, the 2.2 encode and the side-by-side stitching are duplicated, and the literal "Adobe Standard" is used instead of `color::DEFAULT_PROFILE`. In lr_calibrate, the "model" columns use private matrices while the "new" columns use base_tone's.
- **Scenario:** Someone corrects the matrix in `base_tone.rs`. lr_calibrate's `adobe()` model and EV fit keep the old one, so one printed table compares columns built on different colour spaces and the fitted EV is biased.
- **Fix (recommendation):** Import `base_tone::{SRGB_TO_PROPHOTO, PROPHOTO_TO_SRGB, srgb_encode}` and `color::DEFAULT_PROFILE`, and move `ramp` and the side-by-side writer into a small shared examples module. See also COL-21.
- **Verifier:** Confirmed the private matrices in lr_calibrate (`16-20`, `57-61`) alongside `base_tone::apply` use, and `inv(&SRGB_TO_PP)` in default_look. Drift risk is limited to dev tools.

**COL-16 · lr_calibrate cannot reproduce the shipped BASE_TONE: the hand-made linear toe below 2^-8 is not in the tool** — docs-drift · CONFIRMED · found by U37
- **Where:** `crates/pipeline/examples/lr_calibrate.rs:221` (231-269), `crates/pipeline/src/base_tone.rs:8-22`, `docs/architecture/pipeline.md:203`, `pipeline.md:213`, `docs/old/TODO-2026-08-29.md:991`
- **What:** Docs say the curve was fitted by lr_calibrate, with a straight line through black below 2^-8. That toe was applied by hand in 43fcbdf. lr_calibrate still prints the raw percentile fit, noisy toe included, as its TABLE line, and nothing says the bottom must be replaced. N and the stop range are re-typed instead of read from the constants.
- **Scenario:** Following TODO #167, a builder re-runs lr_calibrate on another scene or camera and pastes TABLE into BASE_TONE and the WGSL copy. `the_deep_shadows_keep_their_detail` should then fail; if it happens to pass, the flat shadow floor that 43fcbdf removed comes back.
- **Fix (recommendation):** Make lr_calibrate emit the shipped form (replace entries below stop -8 with the line through black), take N and the range from `BASE_TONE.len()`, `BASE_TONE_MIN_STOP` and `BASE_TONE_MAX_STOP`, and say in the header that TABLE is ready to paste.
- **Verifier:** Confirmed entries 0-18 of the shipped table are an exact geometric line not produced by the tool. Downgraded to LOW: the shadow test guards the silent-loss case, and both `base_tone.rs` and pipeline.md describe the toe.

**COL-17 · acr3_curve module now holds the live hue-preserving tone helper while its namesake curve is comparison-only; its module doc implies the ACR3 curve is applied** — naming-drift · CONFIRMED · found by U05
- **Where:** `crates/pipeline/src/acr3_curve.rs:1`, `acr3_curve.rs:156` (rgb_tone), `crates/pipeline/src/base_tone.rs:14`, `base_tone.rs:79`, `docs/architecture/pipeline.md:217-219`
- **What:** The module doc says this is what Lightroom applies when a profile has no tone curve, but `ACR3_DEFAULT`/`acr3_default` are used only by examples and tests. The production use of the module is `rgb_tone`, called by `base_tone::apply` and the natural helper for the COL-1 fix.
- **Scenario:** A builder looking for "the curve applied to raws without a profile curve" edits the ACR3 table and nothing changes on screen. Someone tidying comparison-only code could delete the module and lose `rgb_tone`.
- **Fix (recommendation):** Move `rgb_tone` into `base_tone.rs` or a small `tone` module, and reword the module doc to "Adobe's older default curve, kept for comparison", or move the table into the examples.
- **Verifier:** Confirmed production uses only `rgb_tone` (`base_tone.rs:79`).

**COL-18 · base_tone::apply names a shader function that doesn't exist and is not an exact twin of display_encode: CPU lets negative linear sRGB into the ProPhoto matrix, GPU clamps first** — correctness · CONFIRMED · found by U05
- **Where:** `crates/pipeline/src/base_tone.rs:76` (78), `crates/pipeline/src/shaders/pipeline_common.wgsl:360-364`, `crates/pipeline/src/lib.rs:3072`
- **What:** The doc calls `apply()` the CPU twin of `base_tone_rgb`, which does not exist. `display_encode` clamps with `max(c, 0)` before the ProPhoto matrix; `apply()` clamps only after it. The parity test uses only non-negative colours.
- **Scenario:** For linear sRGB (0.5, -0.05, 0.1), the CPU gives ProPhoto green about 0.008 and the GPU about 0.052. Today this affects only `apply()` as a test oracle and `examples/lr_calibrate.rs:105`, plus any future CPU render that trusts it.
- **Fix (recommendation):** Clamp at 0 before the matrix in `apply()`, name `display_encode`/`rgb_tone` in the doc, and add a negative-channel colour to `the_default_look_on_the_gpu_matches_the_cpu`.
- **Verifier:** Confirmed the missing name, the clamp order (`wgsl:361` vs `base_tone.rs:78`) and the non-negative test inputs; no user-visible render affected.

**COL-19 · ColorMatrix is documented as the fallback when a DCP has no ForwardMatrix, but no code implements it: those profiles are listed, then silently render as 'Camera neutral'** — correctness · CONFIRMED · found by U05
- **Where:** `crates/pipeline/src/dcp.rs:199`, `dcp.rs:306-307`, `dcp.rs:352`, `crates/pipeline/src/color.rs:102-108`, `crates/pipeline/src/lib.rs:1887-1895`, `docs/design/color-profiles.md:100-107`
- **What:** The `color_matrix` doc and color-profiles.md promise a ColorMatrix fallback (14 of 4,373 installed profiles lack a forward matrix). `color_matrix` is only blended, never read, so `from_dcp` returns None. The index still lists those profiles, so the picker offers them.
- **Scenario:** On an older camera, the user picks a ColorMatrix-only profile. `decode_raw` falls back to camera_neutral and returns "Camera neutral". The pick is stored but never takes effect, and the dropdown flips back without a message.
- **Fix (recommendation):** Either implement the DNG no-forward-matrix route (invert ColorMatrix, adapt to D50, normalise the neutral) or leave such files out of the index, and fix both docs.
- **Verifier:** Confirmed `build_index` (`dcp.rs:688-711`) indexes every named file and `decode_raw` silently falls back. No Canon R5 profile is affected.

**COL-20 · illuminant_cct knows only six EXIF light sources; other calibration pairs silently skip blending and slot_for falls back to slot 0** — correctness · CONFIRMED · found by U05
- **Where:** `crates/pipeline/src/dcp.rs:223`, `dcp.rs:246`, `dcp.rs:282-291`
- **What:** Only codes 17/3/20/21/22/23/1 map to a temperature; the SDK also maps 2, 4, 9-16, 18/19 and 24. For any other code `blended_for` returns None, and `slot_for`, which treats only 17/3 as warm, returns slot 0 whatever the light.
- **Scenario:** A third-party or user-made DCP calibrated under 17 (A) plus 4 (flash) or 10 (cloudy) renders every shot, daylight included, with the tungsten slot: a strong cool shift. Adobe's own profiles use 17/21, so JW is unaffected today.
- **Fix (recommendation):** Port the SDK's full LightSource-to-temperature table and make `slot_for` compare temperatures.
- **Verifier:** Confirmed the six-code table, the None path and the slot 0 fallback.

**COL-21 · Duplicated colour constants and logic across color.rs, dcp.rs and base_tone.rs** — refactor · CONFIRMED · found by U05
- **Where:** `crates/pipeline/src/dcp.rs:329` (Dcp::render 329-346 vs Look::apply 390-402), `dcp.rs:60-64` vs `crates/pipeline/src/base_tone.rs:46-50`, `dcp.rs:245`, `crates/pipeline/src/color.rs:243-246` vs `261-262`
- **What:** `Dcp::render` re-implements `Look::apply` step for step and is used only by one test, so the COL-1 fix must be made in three places. ProPhoto-to-sRGB exists twice with different stated origins and values differing in the 4th decimal. `blended_for` hard-codes 2856/6504 although `color.rs` owns `CCT_A`/`CCT_D65`, and the matrix lookup is duplicated in `daylight_weight`.
- **Scenario:** After `Look::apply` is reordered, `the_full_chain_keeps_neutral_neutral` still tests the unfixed `Dcp::render` and keeps passing. A DCP render also leaves through dcp's matrix and re-enters ProPhoto through base_tone's slightly different inverse (about 3e-4 round-trip error).
- **Fix (recommendation):** Make `Dcp::render` call `self.look(slot).map(|l| l.apply(cam))`, keep one ProPhoto pair (Adobe's) in a shared place, make `CCT_A`/`CCT_D65` `pub(crate)`, and share a `matrix_pair(raw)` helper.
- **Verifier:** Confirmed all four duplications (render used only by the test at `dcp.rs:984`). Maintainability only.

**COL-22 · DCP index cache records a transient read failure as a permanently broken profile** — error-handling · CONFIRMED · found by U05
- **Where:** `crates/pipeline/src/dcp.rs:692`, `dcp.rs:655-657`, `dcp.rs:701-703`
- **What:** `build_index` turns every `read()` error, including sharing violations or antivirus locks on `File::open`, into an entry with an empty model, and `save_cache` persists it. Later launches reuse that entry while size and mtime are unchanged.
- **Scenario:** Storylight starts while a Lightroom/ACR update rewrites profiles or Defender holds a `.dcp` open. "Canon EOS R5 Adobe Standard.dcp" is cached as broken, so it is missing from the picker on every launch until the file changes. Because `path_for` uses `adobe_standard_direct` only while the index is pending (`lib.rs:1880-1883`), every default open would then render as Camera neutral.
- **Fix (recommendation):** Cache only parse failures; on an io::Error from open or read, skip the entry and mark the cache dirty.
- **Verifier:** Confirmed the error mapping, persistence and reuse (`dcp.rs:687`), and found the default-open consequence worse than first stated. It needs a transient lock at scan time, so it stays rare.

**COL-23 · Grain is keyed to screen pixels, so it swims under a pan and differs between panes** — correctness · CONFIRMED · found by S05
- **Where:** `crates/pipeline/src/shaders/display.wgsl:352`, `display.wgsl:138-146`
- **What:** `grain(c, in.pos.xy, …)` hashes the framebuffer position, not the image position, so the grain pattern and size are fixed to the screen. Whether export matches the viewport was not checked.
- **Scenario:** Grain 50, zoom 4×, drag the easel: the photo moves under a stationary grain field, which reads as a screen overlay. A context pane and the easel show the same area with differently sized grain.
- **Fix (recommendation):** Hash an image-space position (`suv` in photosites, or `t` scaled by output size) so grain belongs to the picture at every zoom and in export.
- **Verifier:** Confirmed `in.pos.xy` is hashed with no reference to `suv`/`t`. Export behaviour not traced.

**COL-24 · White-balance Tint changes brightness by about a third of a stop** — ux · CONFIRMED · found by S06
- **Where:** `crates/pipeline/src/shaders/pipeline_common.wgsl:72`, `pipeline_common.wgsl:270`
- **What:** `white_balance` applies gains (1+t+0.15g, 1-g, 1-t+0.15g) in linear sRGB without normalising luminance. Tint +100 scales Rec.709 luma by about 0.80 (-0.33 EV), Tint -100 by about 1.20 (+0.27 EV), and Temp +100 by about 1.04 (+0.06 EV).
- **Scenario:** A user pulls Tint toward magenta to fix fluorescent green and the photo also gets about a third of a stop darker, so they re-adjust Exposure.
- **Fix (recommendation):** Divide the gain by its Rec.709 luma. Longer term, apply WB in camera space before the profile (see COL-6).
- **Verifier:** The numbers match. The claim that the gain lands after the DCP hue/sat map was not traced; inside `graded_color` it runs first. The shift is noticeable mainly near the slider extremes.

**COL-27 · Only the first black level is used, though CR3 carries one per CFA channel** — correctness · PLAUSIBLE · found by S06
- **Where:** `crates/pipeline/src/lib.rs:2565`, `lib.rs:2661`, `crates/pipeline/src/shaders/demosaic.wgsl:23`, `demosaic.wgsl:60`
- **What:** `demosaic_uniform` and `demosaic_half_with` take `blacklevel.levels.first()` and subtract that one value from R, G1, G2 and B, although rawler's CR3 decoder reads four per-channel levels. Any per-channel offset error is then multiplied by that channel's WB gain.
- **Scenario:** If a body's red black level is 2 DN above the first entry, red keeps about +1.4e-4 of range times a WB gain of about 2. That is invisible at normal exposure, but a deep shadow lifted 3-4 EV would likely take a faint red/magenta cast (estimate).
- **Fix (recommendation):** Pass four black levels (one per quad position) in the uniform and subtract per site in `norm_at` and the CPU twin.
- **Verifier:** The code matches the finding. The R5's actual per-channel spread, and so whether a visible cast appears, is not established.

### NIT

**COL-28 · hsm_probe re-parses the DCP by hand and indexes dims without checking them** — style · CONFIRMED · found by U37
- **Where:** `crates/pipeline/examples/hsm_probe.rs:29` (7-15, 31), `crates/pipeline/src/dcp.rs:433`
- **What:** hsm_probe reads the hue/sat map tags straight from the TIFF instead of using `dcp::read`, indexes `dims[0]`/`dims[1]` without a length check, and checks the s=0 invariant on only value slice 0 of map 1.
- **Scenario:** A DCP with data but a missing or short dims tag panics with index out of bounds. On a 3D map the invariant is reported for one slice only.
- **Fix (recommendation):** Use `dcp::read(&p)?.hue_sat_map` and `Table.dims`, loop over every value slice, and cover map 2.
- **Verifier:** Confirmed the hand parsing, the unchecked index and the single-slice check.

**COL-29 · lr_calibrate: negative half of the EV search is dead, a no-op clamp, and an undocumented third argument** — style · CONFIRMED · found by U37
- **Where:** `crates/pipeline/examples/lr_calibrate.rs:168`, `lr_calibrate.rs:59`, `lr_calibrate.rs:256`, `lr_calibrate.rs:9`, `lr_calibrate.rs:110`, `lr_calibrate.rs:274`, `crates/pipeline/examples/default_look.rs:119`
- **What:** The EV fit searches -0.5..+2.5, but `adobe()` clamps with `ev.max(0)`, so the negative points are identical (default_look has the same clamp). `table[N-1].max(1.0).min(1.0)` is just `1.0`. The optional `[out.jpg]` argument is read with `std::env::args().nth(3)` and missing from the usage text.
- **Scenario:** A Lightroom export with -0.3 EV applied fits to "+0.00 EV" with no warning.
- **Fix (recommendation):** Start the grid at 0 or support negative exposure; write `table[N - 1] = 1.0`; read `out.jpg` from the same iterator and list it in the usage.
- **Verifier:** Confirmed all three.

**COL-30 · as_shot_neutral's fallback neutral (0.5, 1.0, 0.7) is an unexplained magic value and can mix with real reciprocal coefficients** — style · CONFIRMED · found by U05
- **Where:** `crates/pipeline/src/color.rs:228`, `color.rs:224-227`
- **What:** Each channel falls back on its own to 0.5/1.0/0.7 when its coefficient is invalid, with no stated origin, so a fallback value can sit next to unnormalised real reciprocals. rawler itself signals "no WB" with NaN and substitutes 1.0 for all channels.
- **Scenario:** `wb_coeffs = [NaN, 1024, 1500, NaN]` gives a neutral of (0.5, 1/1024, 1/1500), so the CCT, daylight weight and DCP slot pick are arbitrary.
- **Fix (recommendation):** If any channel is invalid, use the fallback for all three (or daylight weight 1.0), and document where the constants come from.
- **Verifier:** Confirmed; mixed-validity coefficients are unusual. Robustness only.

**COL-31 · ColorProfile's PartialEq compares by name only, so profiles with different matrices compare equal; nothing in production uses it** — refactor · CONFIRMED · found by U05
- **Where:** `crates/pipeline/src/color.rs:77`
- **What:** `camera_neutral()` uses the same name for every camera and scene blend, and `from_dcp_for_light` reuses the DCP name for every blend weight, so `==` holds for profiles with different `cam_to_srgb` and look.
- **Scenario:** A future check such as "if new_profile != current_profile, re-upload the look buffer" would skip the upload between an R5 and a 5D III photo (both "Camera neutral") or between a tungsten and a daylight shot, and render with the wrong matrix.
- **Fix (recommendation):** Delete the impl; if identity is ever needed, compare name plus a hash of the matrices and the blend weight.
- **Verifier:** Confirmed name-only equality and no production `==`/`!=` on ColorProfile. Latent hazard only.

**COL-32 · 'A stop above white' comment checks 1.5, which is about 0.6 stop** — style · CONFIRMED · found by U03
- **Where:** `crates/pipeline/src/lib.rs:3067`
- **What:** The comment says "a stop above white still has room", but the assert is on `toned[len-2]`, whose input is 1.5 (log2 = 0.58 stop). The 2.5 entry is not checked.
- **Scenario:** The comment says inputs of 2.0 or more stay below display white; the test only shows that 1.5 does.
- **Fix (recommendation):** Say "about half a stop above white", or assert on `len-1` (2.5) if a full stop of headroom is intended.
- **Verifier:** Confirmed the 12-entry values array and which index is asserted.

### Already tracked, still true

- **COL-8 · Tone and parametric-curve regions are defined in linear light, so 'Shadows' reaches into the upper mid-tones and 'Lights' is squeezed into the top band** (MED, correctness) — tracked: partly, `docs/architecture/pipeline.md` notes H/S/W/B not re-tuned. CONFIRMED. The tracked note does not cover the parametric curve (`pipeline_common.wgsl:82-98`): its Shadows region acts up to about 63% encoded brightness, and with the base look scene 0.18 displays near 70% yet still gets half the Shadows effect. The original Lightroom-import scenario does not apply (no ParametricShadows import exists); the defect is the sliders acting on the wrong tonal bands.
- **COL-9 · Profiles with their own tone curve get neither the default look nor any baseline exposure: Camera Matching renders likely darker than Lightroom** (MED, correctness) — tracked: TODO #167 (adjacent). PLAUSIBLE. `baseline_exposure_offset` and `default_black_render` (`dcp.rs:213-218`) have no consumer, and `gets_base_look` skips base_tone for curve profiles, so nothing supplies the baseline on that path. The size and even the direction of the brightness gap are unmeasured, because Camera Matching DCPs often carry a negative offset. Related to COL-6.
- **COL-12 · Picker lists Storylight's 'Camera neutral' next to Adobe's Canon 'Camera Neutral' DCP: two different profiles told apart only by one letter's case** (LOW, naming-drift) — tracked: `docs/design/color-profiles.md` "Still undecided" (internal names not reviewed). CONFIRMED. The collision exists on this machine and `lib.rs:1864-1865` separates them only by a case-sensitive `==`. The tracked entry does not mention the collision. Suggested rename: something no DCP uses, with the old string kept as an alias for stored edits.
- **COL-25 · Default look is a one-frame R5 fit applied to every camera and to Camera neutral** (LOW, correctness) — tracked: TODO #167 (still open). PLAUSIBLE. `base_tone.rs:21-22` itself cites one frame of one camera, and `gets_base_look` applies it to every curve-less profile on every camera. The per-camera baseline error against Lightroom is unmeasured.
- **COL-26 · An open of a photo set to a named DCP blocks on the profile index's OnceLock while the below-normal-priority warm thread builds it; an explicit 'Adobe Standard' also waits although the direct read could serve it** (LOW, main-thread) — tracked: DECISIONS-TO-REVIEW, "A photo you set to a named colour profile still waits for the profile index on a cold scan". PLAUSIBLE. The wait is a recorded decision. Two parts are not covered by it: the priority inversion (the waiting decode blocks on a below-normal build), and a stored literal "Adobe Standard" going through `for_camera` (`lib.rs:1871`) instead of `adobe_standard_direct`. The caller is a decode worker, not the window thread, and this only happens on a cold or invalidated cache.
