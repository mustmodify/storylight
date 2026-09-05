## Develop and the render path (DEV)

This area covers the Develop tab (ui/develop.js plus the Develop parts of ui/library.js), the open path (`open_image`, decode-ahead, `develop_save`, `develop/set` and undo), the render thread (render.rs) and the GPU pipeline crate (lib.rs and the WGSL shaders). The raw path for an R5 CR3 is fast and well built, but saving has several data-safety holes. Most of them come from one pattern: the sliders stay live and `currentDevelopPath` stays armed when the screen state and the stored edit disagree. The resulting writes replace the whole edit and the history cannot undo them. Fix these first:
- **DEV-1:** a gesture made while a photo is opening overwrites that photo's stored edit.
- **DEV-8:** switching tabs redraws every slider at its default, so the next nudge resets the real value.
- **DEV-4:** the masked sensor border is rendered on every CR3, and it biases the Lightroom calibration.
- **DEV-5:** a Welcome filler photo opens under the previous pile's context.

The non-raw open path (DEV-9, DEV-10, DEV-14, DEV-30) is the weakest technically, but it matters less for a raw shooter.

### CRITICAL

**DEV-1 · A Develop gesture made while the next photo is still opening overwrites that photo's whole stored edit** — data-safety · CONFIRMED · found by X06, X01, S09, U17, U08, S05, X02 (×7)
- **Where:** `ui/develop.js:3134` (gesture path). Also `ui/library.js:3132-3146` (loadDevelopPhoto), `ui/develop.js:1737-1751` (resetDevelop), `ui/develop.js:1504-1522` (slider handlers), `ui/develop.js:1574-1584` (saveDevelop), `ui/develop.js:304-327` (setProfile), `ui/develop.js:752-758` (crop up), `app/src-tauri/src/mutations/develop.rs:78`, `app/src-tauri/src/main.rs:598`, `app/src-tauri/src/main.rs:1021`.
- **What:**
  - loadDevelopPhoto points `currentDevelopPath` and the history at photo B and resets `developState` to the defaults. It then awaits `open_image`, which takes about 800 ms and up to 60 s.
  - Nothing disables the panel during that wait. A gesture finished in that window sends `develop/set {path: B, before: defaults, after: defaults + change}`, and the receiver writes the whole `after` as B's edit.
  - The open reply then applies B's old stored edit, which was read before the decode. The screen shows the real edit while the catalog holds defaults plus one change.
- **Scenario:** B has a crop, a white balance and +0.7 EV. The user opens B cold, clicks a section reset, or drags and releases Exposure on the blank "Decoding…" easel more than 400 ms before the reply.
  - Both `develop/set` and the 400 ms `develop_save` write defaults plus exposure.
  - The reply repaints B's real edit, so nothing looks wrong.
  - The user steps on. The drain writes the defaults to B's XMP.
  - On the next open, the crop and white balance are gone, in Storylight and in Lightroom. Undo restores only Exposure.
  - If the reply lands within 400 ms of the release, the debounced save heals the row by chance.
  - setProfile has a milder form: a gesture made during the re-decode is replaced by the stale `res.edit`, which `saveDevelop()` then stores. That loses only that one gesture, and the slider snaps back visibly.
- **Fix (recommendation):** Until the open reply has applied B's stored edit, block or hold `develop/set` and `develop_save` for B: make the panel inert, or gate the handlers on an "open replied for currentDevelopPath" flag. Or send only the changed keys and merge them into the stored row on the receiver. In setProfile, keep `developState` rather than applying `res.edit` wholesale.
- **Verifier:** Traced end to end and confirmed. One verifier rated it HIGH, because the timing is unusual (a cold open of about 800 ms or more; a decode-ahead hit leaves almost no window). The other kept CRITICAL, because the loss is silent, cannot be undone and reaches the XMP. The trigger can be a single click (section reset or double-click).
- Also covers DEV-3: the same mechanism, filed separately at HIGH, with the setProfile half and a proposed gate on all slider, reset, dblclick and geometry handlers.

### HIGH

**DEV-4 · Masked sensor border is rendered: rawler's crop_area is never applied, so every CR3/CR2 shows non-image rows/columns** — correctness · CONFIRMED · found by U02, S06 (×2)
- **Where:** `crates/pipeline/src/lib.rs:1853`, `lib.rs:1904`, `lib.rs:1908-1911`, `lib.rs:2656-2659`, `crates/pipeline/examples/lr_calibrate.rs:116,211`, `docs/architecture/data.md:59-62`
- **What:** decode_raw takes the full sensor size from `raw.width/height` and uploads the whole Bayer plane. No code reads `crop_area` or `active_area`. On an R5 the working image, histogram, full-res window and crop readout therefore include about 160 columns and 122 rows of optical-black area.
- **Scenario:** Open any R5 CR3. A near-black band shows on the sensor's left and top edges. The crop tool reports 8352x5586 where Lightroom reports 8192x5464. The histogram counts about 4% extra near-black pixels. lr_calibrate compared this uncropped render against Lightroom's cropped export, so the fitted BASE_TONE is biased brighter. The direction of that bias is certain; its size is not measured.
- **Fix (recommendation):** Crop the plane to `raw.crop_area`, then `active_area`, then the full frame, before upload and before the CPU demosaic. Keep CFA parity when the crop origin is odd (rawler has `cropped_cfa()`). Then re-run lr_calibrate, refit BASE_TONE and update data.md.
- **Verifier:** Confirmed on every CR3/CR2. A repo grep finds no use of crop_area or active_area. Use crop_area first, because CR3's active_area is a different clamped rectangle. The border is normally on the left and top.

**DEV-5 · A Welcome filler photo opens in Develop under the previous developContext: wrong Info card and title, arrows step an unrelated pile, Analysis shows a different photo** — correctness · CONFIRMED · found by U08, X06, U33 (×3)
- **Where:** `ui/library.js:4030`, `ui/library.js:3109-3124`, `ui/library.js:3168-3201`, `ui/library.js:3221-3252`, `ui/analysis.js:86-89`, `ui/analysis.js:204-214`, `docs/app.md:364-366`
- **What:** Home filler tiles call `openInDevelop(path)` without a grouping, and openInDevelop replaces `developContext` only when a grouping is passed. The filler photo then opens under whatever context was opened earlier. That stale context drives the Info card, the window title, arrow stepping, decode-ahead, Esc/Back and the whole Analysis view.
- **Scenario:**
  - The user edits IMG_100 from pile A, goes Home and clicks a filler tile for IMG_900. Develop shows IMG_900, but the title and Info card say IMG_100, "3 of 12".
  - Right loads A's frame 4. Analysis measures IMG_100.
  - Clicking the Develop tab runs syncDevelopToContext, which replaces IMG_900 with A's frame.
  - On a fresh session with no earlier context, Analysis says "Open a photo from the Library" while a photo is open.
  - Edits still go to the right photo.
- **Fix (recommendation):** Always set `developContext` in openInDevelop. Without a grouping, use a one-frame context `{collection:null, key:null, title:null, frames:[{path}], index:0}`. Update docs/app.md:364-366.
- **Verifier:** Confirmed. It is the only caller without a grouping, and nothing resets the context. No data is lost, so HIGH rather than CRITICAL.
- Also covers DEV-7: the same root cause, seen from the Analysis view, including the Develop tab swapping the user's photo out.

**DEV-8 · Switching Develop tabs redraws every slider at its default, not the photo's value** — correctness · CONFIRMED · found by U17
- **Where:** `ui/develop.js:1481`, `ui/develop.js:1484`, `ui/develop.js:1317`, `ui/develop.js:1489`, `ui/develop.js:409-430`
- **What:** buildDevelopPanel writes each slider's readout and position from `r.def`, not from `developState`, and setDevelopTab rebuilds the panel on every tab click. The same rebuild loses the crop button's "on" state and the user's expand/collapse choices.
- **Scenario:** Open a photo with Exposure +1.00, click Color, then click Light. Exposure reads +0.00 with the thumb at centre, while the photo still renders at +1. A nudge sets about 0 and saves it. Ctrl+Z recovers it.
- **Fix (recommendation):** Build rows from `developState[r.k]`, or run one "sync sliders from state" helper at the end of buildDevelopPanel. Render the crop button with `cropToolOn`. Keep collapse state in a module map.
- **Verifier:** Reproduced. It hits every photo whose edit is outside the tab it opened on. HIGH rather than CRITICAL, because the picture jumps visibly and undo restores the value.

### MED

**DEV-9 · Opening a JPEG/TIFF/PNG in Develop decodes it and runs per-pixel powf single-threaded on the render thread, and the neighbour is never prefetched** — perf · CONFIRMED · found by S05, P06, U02, S14, X07, P01, P03, U13, U24, P05 (×10)
- **Where:** `crates/pipeline/src/lib.rs:2104-2124`, `app/src-tauri/src/render.rs:94-98`, `app/src-tauri/src/main.rs:610-616`, `app/src-tauri/src/main.rs:733-738`
- **What:** For non-raws, `open_image` sends `decoded=None`, so `load_rgb_image` runs on the render thread. It calls `image::open`, then does 3 powf and 4 f16 conversions per pixel in a scalar loop, then uploads. `prefetch_decode` skips non-raws, so every step is a cold open. Slider renders, rects and resizes queue behind it. The time is also reported as GPU time, and main.rs:612 wrongly says this runs "on the main thread".
- **Scenario:** Stepping 12-24 MP phone JPEGs costs roughly 0.4-1.5 s per open. A 45 MP JPEG costs about 2-3 s. All figures are estimates. A superseded load cannot be stopped partway.
- **Fix (recommendation):** Use an exact 256-entry u8-to-f16 LUT. Split decode and upload as for raws: decode on the blocking pool into a value the decode-ahead cache can hold, and allow prefetch for non-raws. Optionally use a half-res working image. Fix the main.rs:612 comment.
- **Verifier:** Confirmed. One verifier rated it HIGH; the context pass cut it to MED because non-raws are the less common path for an R5 shooter.
- Also covers DEV-15: the same render-thread decode, with the CPU/GPU split proposal.

**DEV-10 · Develop opens every JPEG/TIFF with orientation 1: a portrait JPEG shows sideways while its thumbnail is upright** — correctness · CONFIRMED · found by U02, X03, P03, P05, S05 (×5)
- **Where:** `crates/pipeline/src/lib.rs:2113`, `lib.rs:2548-2554`, `crates/ingest/src/lib.rs:563-580`, `app/src-tauri/src/main.rs:698-708`, rawler `decoders/mod.rs:443-466`
- **What:** `load_rgb_image` reads orientation through rawler, which has no decoder for an ordinary JPEG (only Konica Minolta), so it gets 1. The grid's `ingest::orientation_of` uses kamadak-exif and gets it right.
- **Scenario:** Open a portrait phone JPEG (Orientation=6). The grid shows it upright and Develop shows it rotated 90°. `display_aspect` is landscape, so crop insets are saved in the sideways frame, and export renders it sideways.
- **Fix (recommendation):** Read non-raw orientation with the exif crate (`orientation_of`), or have the caller pass it in. Do not also apply `apply_orientation`. Add a test with an Orientation=6 JPEG.
- **Verifier:** Confirmed for JPEG. For TIFF it depends on the Make tag. MED, because R5 raws are unaffected.

**DEV-12 · Escape with the crop tool open leaves Develop instead of closing the crop tool** — correctness · CONFIRMED · found by U08, S05, S15, X06, R02, U17 (×6)
- **Where:** `ui/library.js:3247-3252`, `ui/develop.js:1070-1081`, `ui/index.html:1410-1411`, `ui/main.js:361-385`
- **What:** library.js loads first, so its window keydown handler runs first. It maps Esc to `backToGrouping()`, which switches view synchronously. The crop handler then sees Develop as inactive and returns. "Esc closes the crop tool" works only while a range slider has focus.
- **Scenario:** Press R, drag a crop, press Esc. The app jumps to the grid. `cropToolOn` and the Rust crop mode stay on, so returning to the same photo by tab still shows the crop tool. Esc in Settings opened over Develop does the same.
- **Fix (recommendation):** Skip Escape in the library handler when `cropToolOn` (or zoom) is active, or run the crop handler first with `stopImmediatePropagation`. Better, use one Develop keymap with a defined order.
- **Verifier:** Confirmed via script order and synchronous showView. It works only when `developContext` is null or a slider has focus.
- Also covers DEV-37: the same Esc and crop-tool conflict.

**DEV-14 · Opening a non-raw image wider than the GPU texture limit tears down the whole viewport instead of failing the open** — error-handling · CONFIRMED · found by U02, X03, X04, P05, X08 (×5)
- **Where:** `crates/pipeline/src/lib.rs:2128`, `lib.rs:1954`, `lib.rs:1982`, `lib.rs:1399-1424`, `app/src-tauri/src/render.rs:387-392`, `ui/library.js:3296-3308`
- **What:** `load_rgb_image` (and `load_decoded`'s Bayer and working textures) create textures with no limit check and no error scope. A refusal goes to `on_uncaptured_error`, which marks the viewport lost. The render thread then rebuilds the device, and the UI reopens the photo once before giving up.
- **Scenario:** Open a 20000x6000 panorama. The open fails validation, the device is rebuilt twice and about 2 s of screen are blank, then the UI shows a generic "Couldn't display this photo." A 20000x10000 JPEG is refused cleanly by image's 512 MiB limit. If an iGPU runs out of memory on an R5 load, the result would likely be a reset-and-reopen loop (hypothesis).
- **Fix (recommendation):** Check dimensions against `max_texture_dimension_2d` before decoding, and either return a clear error or downscale. Wrap the load allocations in push/pop_error_scope, as `allocate_image` does. Add a test with an oversized synthetic DecodedRaw.
- **Verifier:** Confirmed. Only `allocate_window` has error scopes.
- Also covers DEV-108: `load_decoded` has no error scope and lost-device recovery is tested only with the Fake target.

**DEV-17 · Gesture writes skip develop_set's backup of a corrupt edit, so the backup never runs in practice** — data-safety · CONFIRMED · found by S09, U10 (×2)
- **Where:** `app/src-tauri/src/mutations/develop.rs:78`, `crates/catalog/src/lib.rs:679-690`, `crates/catalog/src/lib.rs:2431-2451`, `app/src-tauri/src/main.rs:585-587`
- **What:** Only `Catalog::develop_set` stashes an unparseable row in meta. Gestures write through `CatalogTx::develop_write`, which has no backup, although its doc says it is "the same write". The gesture's `develop/set` fires about 400 ms before `develop_save`, so the corrupt row is already gone when the backup check runs.
- **Scenario:** A photo's row is corrupt. It opens at defaults, the user moves a slider, and the corrupt original is replaced with no copy kept.
- **Fix (recommendation):** Put the backup inside `develop_write` (or a shared helper) and correct its doc comment.
- **Verifier:** Confirmed. Only setProfile's bare `saveDevelop` still reaches the backup.

**DEV-18 · Each Develop arrow step draws a black frame even when the neighbour is already decoded** — sequencing · CONFIRMED · found by P05, P06 (×2)
- **Where:** `app/src-tauri/src/main.rs:575`, `app/src-tauri/src/render.rs:566-573`, `main.rs:620-623`
- **What:** `open_image` sends `Msg::Blank` before checking the decode-ahead cache. The idle render thread clears and presents it as its own batch, and the Load arrives about 100 ms later.
- **Scenario:** Culling a prefetched pile with the arrows likely shows a background-coloured flash of about 60-110 ms on every step (estimated, not observed).
- **Fix (recommendation):** Send Blank only on a decode-ahead miss, or from a timer of about 150 ms that the Load cancels. Keep the generation guard.
- **Verifier:** The batching is confirmed in code. `showing_preview` never applies, because the UI never calls `open_preview`. The flicker itself was not observed.

**DEV-22 · Sliders whose default is off-centre have a dead third of their travel (Sharpen Amount/Radius, Color NR, Grain size)** — ux · CONFIRMED · found by S05, U17 (×2)
- **Where:** `ui/develop.js:255-258`, `ui/develop.js:244-247`, `ui/develop.js:233-237`
- **What:** The two-sided `posToValue` puts `def` at the centre, spans `max(def-min, max-def)` each way and clamps. The short side therefore has a dead zone, though the comment says these rows "stay linear automatically".
- **Scenario:** On a raw, the left 32% of Sharpen Amount reads 0, the left 33% of Color NR and Grain size reads 0, and the left 37.5% of Radius reads 0.5. On a JPEG the rawDef rows map differently.
- **Fix (recommendation):** Map piecewise: t in [0, 0.5] onto [min, def] and t in [0.5, 1] onto [def, max]. Or put `def` at its proportional position.
- **Verifier:** The arithmetic is confirmed for each row. Grain size and Radius are affected on every photo.

**DEV-23 · A viewport rebuilt while Develop is hidden is never reopened: the Develop tab returns to a blank photo** — error-handling · CONFIRMED · found by S05, S15 (×2)
- **Where:** `ui/library.js:3297`, `ui/analysis.js:204-215`, `app/src-tauri/src/render.rs:342-349,367-384`
- **What:** A device loss detected while Develop is hidden makes a fresh, empty viewport and emits `viewport://reset`. The listener drops the event because Develop is inactive. On return, `syncDevelopToContext` sees the same path and skips the reopen.
- **Scenario:** A driver reset happens while the user is in the Library. Clicking the Develop tab shows an empty rectangle with the sliders still populated, until the user steps.
- **Fix (recommendation):** Set a "needs reopen" flag when the reset arrives while Develop is hidden, and reload `currentDevelopPath` in showView('develop').
- **Verifier:** Confirmed. The ui-smoke test asserts that the event is skipped, but nothing records that a reopen is owed.

**DEV-24 · open_image treats a failed edit read as 'no edit', so the next slider nudge overwrites the stored edit** — data-safety · CONFIRMED · found by U13
- **Where:** `app/src-tauri/src/main.rs:598`, `crates/catalog/src/lib.rs:2435-2459`, `ui/develop.js:1573-1584`
- **What:** `cat.develop_get(&p).ok().flatten()` turns any read error into None, with no log. The photo opens at defaults, and the next gesture writes defaults plus that change over the valid stored edit, with no backup.
- **Scenario:** An I/O error or malformed page on read means the photo opens flat. A nudge then replaces its crop, white balance and tone edit, and the XMP follows. Undo cannot recover it.
- **Fix (recommendation):** On Err, fail the open (or open it read-only) and log the error. Only `Ok(None)` means "no edit".
- **Verifier:** Confirmed. The trigger is rare: a WAL reader with a 5 s busy_timeout makes SQLITE_BUSY unlikely. The consequence is CRITICAL-class, so it is rated MED.

**DEV-25 · Develop undo's photo-wide message-id check makes one dropped step block every older step on that photo** — correctness · CONFIRMED · found by S09
- **Where:** `app/src-tauri/src/mutations/develop.rs:138`, `develop.rs:7-11`, `app/src-tauri/src/mutations/history.rs:240-243`
- **What:** A conflicted step is removed without restoring its `prev_msg`, so `last_change` still names the dropped step. Every older step then fails with "(changed since)", even when its own keys match.
- **Scenario:** Contrast is changed outside the history. Ctrl+Z on the Contrast step correctly conflicts. Ctrl+Z on the older Exposure step then also fails, as does every step before it, one keypress at a time.
- **Fix (recommendation):** When a step is dropped, restore its `prev_msg`, or check message ids per key.
- **Verifier:** Traced and confirmed. Correction: messaging.md does mention the per-photo id. Only the develop.rs module doc overstates "checks just those".

**DEV-26 · A render error after a successful load reports the open as failed, though the photo and its stored edit are on the GPU, so the next nudge saves defaults over the edit** — data-safety · CONFIRMED · found by U24
- **Where:** `app/src-tauri/src/render.rs:669-673`, `render.rs:605-615`, `ui/library.js:3152-3156`, `ui/develop.js:1574-1584`, `crates/pipeline/src/lib.rs:2261-2267`
- **What:** If a Load succeeds but the batch's render then fails (get_current_texture fails twice, or the device is lost), the load waiter gets Err. The UI shows "Open failed" with the sliders at defaults, while `currentDevelopPath` is still armed and the viewport holds the real edit.
- **Scenario:** The open of B errors at render. The user nudges Exposure, and `develop_save(B, defaults + nudge)` overwrites B's edit and its sidecar. Undo holds only defaults.
- **Fix (recommendation):** Reply `Ok(Loaded)` when the load applied, or clear the target before replying Err. In the library.js catch block, disarm saving after *any* failed open: clear `currentDevelopPath` or set a "not loaded" flag. Add a Fake target whose render fails once.
- **Verifier:** Confirmed end to end. Both verifiers note that the UI-side hole is broader: any failed open (decode error, timeout) leaves saving armed. The render-error trigger itself is rare.

**DEV-27 · For DNG files the 'full-resolution embedded preview' is rawler's tiny IFD0 thumbnail (Develop instant preview, loupe, mask trial)** — correctness · CONFIRMED · found by U20
- **Where:** `crates/ingest/src/lib.rs:540`, `ingest/src/lib.rs:423,453-460,487-492,515-519`, `crates/library/src/lib.rs:1174`
- **What:** `oriented_preview_rgb` uses `extract_thumbnail_pixels`. For a DNG that returns the IFD0 reduced-resolution image (about 256 px). The library crate uses `extract_preview_pixels`, so the two "full preview" helpers disagree.
- **Scenario:** For a DNG, the MCP loupe (`get_crop`) cuts a "100% crop" from a 256x171 image and reports that as the frame size. Any instant-preview use is likewise tiny.
- **Fix (recommendation):** Use `extract_preview_pixels` for the preview, crop and full functions, keep the thumbnail call for grid thumbnails, and share one helper with library/src/lib.rs.
- **Verifier:** Confirmed in rawler 0.6 source. Canon files are unaffected, so MED.

**DEV-28 · Develop's instant preview rotates the full 45 MP image before shrinking it to 2048 px** — perf · CONFIRMED · found by U20
- **Where:** `crates/ingest/src/lib.rs:553-557`, `ingest/src/lib.rs:469-482,497-503,436-447`
- **What:** `oriented_preview_rgb` runs a generic rotate over the full 8192x5464 preview, and only then thumbnails it to 2048 px. The same file's thumbnail helper documents the opposite order. The loupe crop also rotates the whole frame just to cut one square out of it.
- **Scenario:** Each portrait (orientation 3/6/8) R5 frame likely costs an extra 100-250 ms and a transient 134 MB (estimated). Rotating at 2048 px would cost about 5 ms.
- **Fix (recommendation):** Shrink first, then rotate. For the crop, map the point into unrotated coordinates, crop, then rotate the crop.
- **Verifier:** The mechanism is confirmed, and the magnitude is consistent with the measured preview_rgb_full p90 of 465 ms. It runs on spawn_blocking.

**DEV-29 · A remembered DCP profile waits on the below-normal-priority index build and bypasses decode-ahead** — perf · CONFIRMED · found by S06
- **Where:** `crates/pipeline/src/lib.rs:1871`, `crates/pipeline/src/dcp.rs:570-573,607-609,631-640`, `app/src-tauri/src/main.rs:617-627`
- **What:** Any stored profile name, including "Adobe Standard", calls `dcp::for_camera`, which blocks on the OnceLock behind the low-priority `sl-dcp-warm` build. That is an action waiting on a chore. `open_image` also skips decode-ahead whenever a profile is set.
- **Scenario:** After a Lightroom update invalidates the index, opening a photo with a stored "Camera Standard" waits for the full parse (documented as about 20 s cold). Stepping frames with picked profiles costs about 800 ms per step.
- **Fix (recommendation):** Resolve a named profile by its conventional path first, as `adobe_standard_direct` does, and fall back to the index on the blocking pool. Key the decode-ahead cache by (path, profile), or prefetch with the neighbour's stored profile.
- **Verifier:** Confirmed. The `adobe_standard_direct` fallback runs only when `profiles_pending` is set, and it never is on this path.

**DEV-30 · 16-bit TIFF/PNG are cut to 8 bits before the f16 edit pipeline** — correctness · CONFIRMED · found by P05
- **Where:** `crates/pipeline/src/lib.rs:2108`, `lib.rs:2116-2124`, `docs/app.md:290-293`
- **What:** `load_rgb_image` always calls `into_rgba8()`, so 16-bit exports lose 8 bits of precision before reaching the Rgba16Float texture.
- **Scenario:** A 16-bit sky gradient TIFF pushed with Exposure +2 or Shadows +80 shows visible 8-bit banding.
- **Fix (recommendation):** Use `into_rgba16()` (or `to_rgba32f`) with a 65536-entry LUT, and keep the 8-bit LUT for 8-bit sources. Fold this into the DEV-9 rework.
- **Verifier:** Confirmed. No decision covers dropping 16-bit precision.

**DEV-32 · The only real-Viewport noise-reduction test cannot see GPU errors, and a failed Viewport::new counts as a skip** — test-gap · CONFIRMED · found by U03
- **Where:** `crates/pipeline/src/lib.rs:3576`, `lib.rs:3542`, `lib.rs:1411-1424`, `lib.rs:1518`
- **What:** The test checks only CPU-side state and never calls `vp.lost()`. `render()` returns Ok even after an uncaptured validation error. `test_viewport` also turns a `Viewport::new` failure into a "skipping: no GPU window" skip, and it never destroys its HWND.
- **Scenario:** A bind-group layout change breaks denoise validation and the test still passes. In the app, the viewport is then reset on every noise-slider change.
- **Fix (recommendation):** Assert `vp.lost().is_none()` after each render. Skip only when no adapter exists, and unwrap other errors. Call DestroyWindow.
- **Verifier:** Confirmed. The test passes on exactly the regression it was written to guard.

**DEV-33 · Real-raw GPU/CPU parity tests and all GPU tests report 'ok' without running in worktrees or on a machine without DX12** — test-gap · CONFIRMED · found by X08
- **Where:** `crates/pipeline/src/lib.rs:4380`, `lib.rs:4312`, `lib.rs:4450`, `lib.rs:2827`, `lib.rs:3052`, `lib.rs:3970`, `lib.rs:3577`, `crates/library/src/analysis.rs:388`
- **What:** `live-tests/` is gitignored, so worktrees contain only the README, and `STORYLIGHT_TEST_RAW` is set nowhere. The real-raw parity tests, and about 20 GPU tests when there is no adapter, `return` early and show as passed.
- **Scenario:** A shader change in a worktree breaks Adobe-profile parity, and `cargo test` prints "ok" for `gpu_matches_cpu_through_an_adobe_profile`. The branch lands.
- **Fix (recommendation):** Mark the real-file tests `#[ignore]` with a documented command, or locate the corpus via an env var or `git rev-parse --git-common-dir`. Add `STORYLIGHT_REQUIRE_GPU=1` in scripts/build.ps1 to turn skips into failures, or at least fail when every GPU test skipped.
- **Verifier:** Confirmed. The worktree holds only README.md and .gitignore, and CONTRIBUTING runs no tests after landing.

**DEV-34 · Film grain is anchored to framebuffer pixels: the photo slides under a fixed noise screen when panning, and grain size changes with zoom** — correctness · CONFIRMED · found by U04
- **Where:** `crates/pipeline/src/shaders/display.wgsl:352`, `display.wgsl:133-143`
- **What:** `grain()` hashes `in.pos.xy` (screen pixels) instead of an image coordinate. It also uses `fract(sin())` on large arguments.
- **Scenario:** At Grain 50, zoomed 2x, panning moves the photo under a still noise field. Going from fit to 8x makes the grain about 20x finer relative to the photo, and each zoom pane gets unrelated grain.
- **Fix (recommendation):** Hash an image-space coordinate (`suv * working_size`), using an integer hash such as pcg.
- **Verifier:** Confirmed. The `sin()` arguments reach about 7e6.

**DEV-35 · Texture (fixed LOD 2 blur) nearly disappears at fit view and inverts in the context panes, because the centre sample's LOD follows the screen** — correctness · CONFIRMED · found by U04
- **Where:** `crates/pipeline/src/shaders/pipeline_common.wgsl:166-170`, `display.wgsl:38`, `histogram.wgsl:69`
- **What:** `local_contrast_ratio` divides an auto-LOD sample by a blur at a fixed working-image LOD. Once the display is minified to or past that LOD, the ratio means nothing.
- **Scenario:** In a 1400 px easel, Texture likely keeps about 20-25% of its 1:1 strength (estimate). In a 1000 px pane it does nothing. In a 300 px strip pane it inverts and aliases. The histogram reads LOD 0, so it shows the full effect.
- **Fix (recommendation):** Compute the screen LOD in fs_main, sample the blur at the screen LOD plus an offset, and pass 0 from the histogram. Check against Lightroom at fit.
- **Verifier:** The mechanism holds and the direction is certain; the percentage is estimated. Clarity and Dehaze are affected in small panes.

**DEV-36 · pipeline.md describes a MoveWindow seam, an active open_preview, and a viewport built on the window thread; the render thread replaced all three** — docs-drift · CONFIRMED · found by R03
- **Where:** `docs/architecture/pipeline.md:17-18`, `pipeline.md:28-30`, `pipeline.md:287-289`, `app/src-tauri/src/render.rs:258-288`, `app/src-tauri/src/main.rs:570-573`
- **What:** pipeline.md says Rust `MoveWindow`s the child. The render thread actually calls SetWindowPos with SWP_ASYNCWINDOWPOS, because a cross-thread sent move hangs. It describes `open_preview` as live, though it is dormant. It also lists a stale "window thread" untested item, which means the Detail texture window.
- **Scenario:** A builder follows the doc and calls `MoveWindow` from a worker, which brings back the measured cross-thread hang.
- **Fix (recommendation):** Document SetWindowPos with SWP_ASYNCWINDOWPOS (link shell.md), mark open_preview dormant, drop the stale item, and fix the main.rs comment.
- **Verifier:** Confirmed. Item (3) refers to the Detail window, not the HWND, and it is still stale.

**DEV-38 · Info-card crop diagram and Shape readout show the previous photo after stepping or opening** — correctness · CONFIRMED · found by U17
- **Where:** `ui/develop.js:1158`, `develop.js:1613-1636`, `develop.js:344-400`, `ui/library.js:3122-3123,3228-3229`
- **What:** `renderInfoCard` runs before loadDevelopPhoto updates the path, state and `fullDims`. After that, no part of the open path refreshes the crop diagram or the readout.
- **Scenario:** Step from A (cropped to 50%) to B (uncropped). The diagram keeps A's thumbnail, crop and sizes until a slider moves, and the Shape readout keeps A's numbers.
- **Fix (recommendation):** Call `updateCropReadout()` and `updateCropPreview()` at the end of applyDevelop and noteProfile.
- **Verifier:** Confirmed. None of resetDevelop, noteProfile or applyDevelop refresh them.

**DEV-39 · Crop readout ignores the user's quarter-turns, so it reports the wrong output size after a 90 degree rotate** — correctness · CONFIRMED · found by U17
- **Where:** `ui/develop.js:528-529`, `develop.js:534`, `develop.js:541-545`, `develop.js:403-407`
- **What:** Crop fractions are over the rotated frame, but `updateCropReadout` multiplies them by the EXIF-only `fullDims`. The other views use `orientedFullDims()`.
- **Scenario:** On an R5 rotated 90° with 1:1 picked, the readout says "8192 x 3643 · 2.25" while the real output is 5464x5464.
- **Fix (recommendation):** Use `orientedFullDims()` and fix the header comment.
- **Verifier:** The arithmetic is confirmed. The readout is wrong; the export is not.

**DEV-40 · Locked-aspect crop drag silently breaks the ratio and the pinned edge at the frame border** — correctness · CONFIRMED · found by U17
- **Where:** `ui/develop.js:710-716`, `develop.js:442-445`
- **What:** The second side is derived from the lock, then `setCropRect` clamps w and h separately and moves x and y. At the frame edge, both the ratio and the anchor break.
- **Scenario:** With a 1:1 lock on a 3:2 photo, dragging a corner toward the viewport corner saves a 1.35:1 crop while the select still says 1:1.
- **Fix (recommendation):** Scale w and h together to fit inside the frame, keeping the anchor edge, then clamp position only.
- **Verifier:** Confirmed. `pointerToFrame` does not clamp, and nothing re-applies the lock on "up".

**DEV-41 · Opening Develop from the Library is always a cold ~1 s decode; the focused loupe frame could be decoded ahead** — sequencing · CONFIRMED · found by P06
- **Where:** `ui/library.js:3151`, `library.js:2471`, `library.js:3237-3244`, `app/src-tauri/src/main.rs:731-763`
- **What:** Decode-ahead starts only after a Develop open, so the first open from a pile drawer always pays the full decode on a blank viewport.
- **Scenario:** Culling in the loupe and opening the keeper takes about 0.9-1.0 s. With a focus prefetch it would take about 100 ms (estimated).
- **Fix (recommendation):** Add a debounced (300-500 ms) single-frame prefetch from moveFocus: one entry, dropped on focus change, and skipped when health is orange or red.
- **Verifier:** Confirmed as new. The cold-open gap is logged as deferred in concerns.md with a different fix proposed. The one-entry bound and the health gate are needed.

**DEV-42 · An older build drops the develop settings it doesn't know when it saves an edit, and the drain then copies the cut-down edit into the XMP sidecar** — data-safety · CONFIRMED · found by P-C1
- **Where:** `app/src-tauri/src/main.rs:776-778`, `app/src-tauri/src/mutations/develop.rs:45-51,78,133-147`, `ui/develop.js:1580,1600,1613-1631,325-326`, `crates/catalog/src/lib.rs:2452-2457,681-689`
- **What:** `DevelopEdit` has `#[serde(default)]` but no catch-all for unknown fields. Every write path (`develop_save`, `develop/set`, undo) round-trips through the struct and replaces the whole blob, so a build without a field deletes it. `xmp_dirty` then pushes the reduced edit into the sidecar.
- **Scenario:** A newer build stores Colour NR 0 and Sharpen 0. An older exe on the same AppData catalog nudges Exposure, and both fields disappear. Back in the newer build they read as None and come back as the raw defaults (25 and 40), and the sidecar matches.
- **Fix (recommendation):** Add `#[serde(flatten)] extra: Map<String, Value>` to DevelopEdit, merge key by key in `develop_set` and `develop_write`, and make `normalize()` keep the extras.
- **Verifier:** Confirmed. It needs version skew, which is routine in the worktree/branch-exe workflow because all builds share one catalog. The claim that it "happened in practice" is not backed by evidence. One verifier said HIGH; the context pass rated it MED.

**DEV-43 · A stored edit that is valid JSON but doesn't fit DevelopEdit is shown as defaults, then overwritten with no backup, despite the comment saying it is backed up** — data-safety · CONFIRMED · found by P-C1, X04, U27, S05 (×4)
- **Where:** `app/src-tauri/src/main.rs:585-606`, `crates/catalog/src/lib.rs:2443-2451`, `lib.rs:681-689`, `app/src-tauri/src/mutations/develop.rs:46`, `develop.rs:59-60,77-78,134`
- **What:** `develop_set` backs up only text that is not valid JSON at all, and `develop_write` never backs up. `normalize()` does `unwrap_or_default()`, so one mistyped field (a null for an f32, a float for `rotate_quarters`) makes the whole edit Default. `set` or `step` then writes defaults over every setting.
- **Scenario:** This is a hypothesis: no current writer produces such JSON. Suppose a branch changes a field's type. The other build opens the photo at defaults, and the first nudge or undo writes defaults plus that key. Nothing is stashed, and the sidecar follows.
- **Fix (recommendation):** Stash the previous value whenever it fails to deserialize as DevelopEdit. Make `normalize()` return Result, so set fails and step refuses. Make the main.rs comment match the code.
- **Verifier:** The mechanism is confirmed. The data loss is latent; the misleading comment and the missing backup are real now.
- Also covers DEV-103: normalize turns any unparseable edit into all-defaults, in both `set` and undo.

**DEV-44 · Crop drag is never committed if capture is lost or Escape closes the tool mid-drag (no WM_CAPTURECHANGED handling)** — correctness · CONFIRMED · found by P-C4, U13, S15, U17 (×4)
- **Where:** `app/src-tauri/src/main.rs:369` (`main.rs:339-348`), `ui/develop.js:734`, `develop.js:752-758`, `develop.js:1078-1080`, `develop.js:503-515`, `develop.js:1036-1045`
- **What:** `viewport_wndproc` emits "up" only on WM_LBUTTONUP. It ignores WM_CAPTURECHANGED and WM_CANCELMODE. `setCropTool(false)` (R or Esc mid-drag) leaves `cropDrag` set, and the later "up" is then ignored because the tool is off. In every case the crop shown on screen is never saved and never gets an undo entry.
- **Scenario:** Drag a crop edge, then press Alt+Tab, press R or Esc, or let a system dialog take capture, and step to another photo. The crop is not persisted unless some later edit saves the whole state. The next press takes its "before" from the unsaved state. A zoom pan gets stuck the same way.
- **Fix (recommendation):** Handle WM_CAPTURECHANGED and WM_CANCELMODE by emitting "up" or "cancel". In `setCropTool(false)`, finish (commit undo and save) or discard an open `cropDrag`.
- **Verifier:** Confirmed. A grep finds no handler for either message. It is an uncommon path, so MED.
- Also covers DEV-54 (capture loss, filed LOW) and DEV-91 (crop tool turned off mid-drag, filed LOW).

**DEV-45 · The scale used to place the photo window (GetDpiForWindow) can differ from the page's devicePixelRatio, which develop.js assumes are equal** — correctness · PLAUSIBLE · found by S15
- **Where:** `app/src-tauri/src/render.rs:268-275`, `ui/develop.js:1054-1062`, `ui/develop.js:833`
- **What:** `place_window` scales CSS pixels by GetDpiForWindow/96. If WebView2 folds Windows text scaling into devicePixelRatio, as its docs describe, the two would disagree.
- **Scenario:** If the hypothesis holds, at Text size 125% the photo covers the bottom 11 px of the header, is 20% too small, and the label band no longer matches.
- **Fix (recommendation):** Send `window.devicePixelRatio` with `set_viewport_rect` and use it in `place_window`.
- **Verifier:** The code matches the finding. The WebView2 behaviour was not observed.

**DEV-46 · Moving the window to a monitor with a different scale leaves the native photo window at its old pixel size and position** — correctness · PLAUSIBLE · found by S15
- **Where:** `ui/main.js:1238`, `app/src-tauri/src/render.rs:268`, `app/src-tauri/src/main.rs:326-384`
- **What:** Only a ResizeObserver and showView re-place the window. tao keeps the logical size across a DPI change, so the observer likely does not fire, and WM_DPICHANGED_AFTERPARENT is not handled.
- **Scenario:** Drag a non-maximized Develop window from a 150% display to a 100% one. The photo likely stays 1.5x too large and covers the slider panel, until a resize or view switch.
- **Fix (recommendation):** Watch `matchMedia` on the resolution and call `syncViewportRect`, or handle WM_DPICHANGED_AFTERPARENT.
- **Verifier:** Plausible, not confirmed. Rounding during the change may fire the observer and fix it by accident. It recovers on any resize, so MED rather than HIGH.

### LOW

**DEV-47 · clear_decode_cache frees up to ~280 MB on the window thread; its ALLOWED reason understates this** — main-thread · CONFIRMED · found by U13, S15, P01, P03, P05, P06 (×6)
- **Where:** `app/src-tauri/src/main.rs:769`, `main.rs:72-82`, `app/src-tauri/src/sync_commands.rs:29`, `ui/main.js:367`
- **What:** The sync command drops up to three Bayer planes (about 93 MB each) on the window thread while holding the cache lock. `insert` also evicts under the lock, so `prefetch_decode` on the window thread can wait on it.
- **Scenario:** Leaving Develop after stepping a pile likely costs about 5-30 ms on the window thread (estimated).
- **Fix (recommendation):** `mem::take` the entries under the lock and drop them on a worker. Do the same for the evicted entry in insert, and reword the ALLOWED reason.
- **Verifier:** Confirmed. The magnitude is below the 100s-of-ms threshold, but it breaks the letter of CONTRIBUTING §6b. One verifier suggested MED.

**DEV-48 · Comments still say work runs on the window or main thread, and refer to a retired ledger** — docs-drift · CONFIRMED · found by P06, X03, U02, S05, X04 (×5)
- **Where:** `crates/pipeline/src/lib.rs:1725`, `lib.rs:3621`, `app/src-tauri/src/main.rs:610-613`, `main.rs:491-498`, `main.rs:1467-1472`, `app/src-tauri/src/library_cmds.rs:1437`
- **What:** `ensure_detail` says "this is the window thread". `open_image` says non-raws load "on the main thread"; both now run on the render thread. `library_new_collection` says it saves the ledger, which no longer exists. The thumb sweep is described as low-priority, but nothing lowers its priority.
- **Scenario:** A builder judges a blocking call against the wrong thread.
- **Fix (recommendation):** Name the render thread, and drop the ledger reference.
- **Verifier:** Each line was confirmed.

**DEV-49 · An open closes the crop tool but leaves VIEWPORT_CURSOR set, so a resize/move cursor sticks over the next photo** — correctness · CONFIRMED · found by U24, S05, S15 (×3)
- **Where:** `app/src-tauri/src/render.rs:611`, `render.rs:636-639`, `app/src-tauri/src/main.rs:355-367`, `ui/develop.js:389`, `develop.js:726`
- **What:** The Load arm clears `CROP_TOOL_ACTIVE` but not `VIEWPORT_CURSOR`, and JS's `lastCursor` stays stale.
- **Scenario:** With the crop tool open and the pointer on a corner, step to the next photo. The resize cursor stays over the whole photo.
- **Fix (recommendation):** Reset `VIEWPORT_CURSOR` in the Load arm, or use a shared close helper, and reset `lastCursor` in noteProfile.
- **Verifier:** Confirmed.

**DEV-50 · flushDevelopSave has outgrown its name; on the undo path it drops a queued render, and it swallows save errors** — naming-drift · CONFIRMED · found by U17, R02, S09 (×3)
- **Where:** `ui/develop.js:1594-1601`, `develop.js:1686`, `ui/library.js:3133`
- **What:** It cancels the queued `set_params`, sends the gesture and flushes the save. stepDevelopHistory calls it on the same photo, and its `develop_save` has `.catch(() => {})`.
- **Scenario:** Drag fast and press Ctrl+Y with nothing to redo. The picture lags the slider until the next push. A failed save on a photo step leaves no log line.
- **Fix (recommendation):** Split it into `leavePhoto()` and `flushSave()`, and log the catch.
- **Verifier:** Confirmed. It needs tight timing.

**DEV-51 · Slider 'set value + position + readout' logic is copied six times, with five copies of the default formatter** — refactor · CONFIRMED · found by S05, R02, U17 (×3)
- **Where:** `ui/develop.js:1476`, `develop.js:376-382`, `develop.js:496-500`, `develop.js:1378-1385`, `develop.js:1510-1531`, `develop.js:1553-1559`, `develop.js:1620-1629`
- **What:** The same set/position/format logic is repeated across the file. noteProfile has already drifted (it uses `String(r.def)`), and buildDevelopPanel's copy is the root cause of DEV-8.
- **Scenario:** Adding a slider with a custom fmt needs six edits.
- **Fix (recommendation):** Add `ROW_BY_KEY`, `fmtFor(row)` and `setControl(row, v)` helpers and use them everywhere.
- **Verifier:** Confirmed. The formatter is copied six times, not five.

**DEV-52 · Develop's crop/rotate panel asks for a 200 px thumbnail, which costs a cold 45 MP decode on top of the cached 320 px** — perf · CONFIRMED · found by S14, P03, P06 (×3)
- **Where:** `ui/develop.js:571`, `ui/main.js:83`, `crates/ingest/src/lib.rs:657-666`
- **What:** 200 px is its own cache key, so the first crop preview of each frame decodes the embedded preview again, alongside the raw decode.
- **Scenario:** Likely about 0.45 s of extra CPU per cropped frame (estimated).
- **Fix (recommendation):** Use the default 320 px.
- **Verifier:** Confirmed. It is the only caller that passes 200.

**DEV-53 · renderDevelopNav renders no nav: it empties #develop-nav, then draws the Info card and the window title** — naming-drift · CONFIRMED · found by U22, U08, R02 (×3)
- **Where:** `ui/library.js:3168-3201`, `ui/index.html:1228-1230`, `ui/library.js:3203-3204`
- **What:** The function's real jobs are the Info card and the title. `#develop-nav` is a hidden, always-empty hook, and the backToGrouping doc mentions a "←" button that no longer exists.
- **Scenario:** A builder searching for where the Info card and title are drawn won't find it.
- **Fix (recommendation):** Rename it to `showDevelopIdentity(ctx)`, delete `#develop-nav` and `.dev-nav`, and fix the doc.
- **Verifier:** Confirmed.

**DEV-55 · decode_ahead_wait polls with a 15 ms sleep instead of waiting on a condition** — perf · CONFIRMED · found by P01, P05 (×2)
- **Where:** `app/src-tauri/src/main.rs:532-553`, `main.rs:95`, `main.rs:117`, `crates/library/src/lib.rs:369`
- **What:** A sleep-poll adds 0-15 ms to exactly the opens that decode-ahead exists to speed up. `wait_for_scans` uses the same pattern with 50 ms.
- **Scenario:** Fast arrow-stepping onto an in-flight prefetch gains up to 15 ms per step.
- **Fix (recommendation):** Use a Condvar on the cache mutex, notified by insert and by Inflight's drop.
- **Verifier:** Confirmed. Minor.

**DEV-56 · Leaving Develop for the Analysis view frees the decode-ahead, so returning re-decodes** — sequencing · CONFIRMED · found by U23, P06 (×2)
- **Where:** `ui/main.js:366-368`, `ui/library.js:3236-3244`, `ui/analysis.js:204-214`, `app/src-tauri/src/main.rs:767-770`
- **What:** showView clears the cache on any exit from Develop, including to Analysis, which shares the context.
- **Scenario:** Develop to Analysis, back, then arrow: a cold decode of about 800 ms (estimated).
- **Fix (recommendation):** Skip `clear_decode_cache` when the destination is Analysis.
- **Verifier:** Confirmed.

**DEV-57 · Decode-ahead waits: superseded opens not re-checked, provisional results discarded, non-default profiles never hit** — perf · CONFIRMED · found by U13
- **Where:** `app/src-tauri/src/main.rs:620`, `main.rs:532-553`, `main.rs:118-122`, `main.rs:731-763`
- **What:** There are three problems:
  - OPEN_GEN is not re-checked after a wait of up to 10 s.
  - A provisional decode (made while the DCP index is still warming) is not cached, so the open that waited for it decodes again.
  - Stored profiles always miss the cache.
- **Scenario:** During DCP warm-up, each step likely costs about 2 × 800 ms. A step back to a photo with a stored "Camera neutral" profile always decodes (estimated).
- **Fix (recommendation):** Re-check OPEN_GEN after the wait, let the waiter use the provisional result, key the cache by (path, profile), and use a Condvar.
- **Verifier:** All three parts confirmed. The costs are estimated.

**DEV-58 · OpenResult.decode_ms carries the whole open time and the UI labels it 'Decode'** — naming-drift · CONFIRMED · found by U13, U08 (×2)
- **Where:** `app/src-tauri/src/main.rs:715`, `main.rs:434`, `main.rs:638`, `main.rs:673`, `ui/develop.js:319-320`, `ui/library.js:3148-3149`
- **What:** The field holds `start.elapsed()` for the whole open, but the UI prints it as "Decode: N ms". The stats string is built in two places.
- **Scenario:** A decode-ahead hit shows "Decode: 150 ms", which points perf work at the decoder.
- **Fix (recommendation):** Rename the field to `open_ms` and the label to "Open", or send both figures. Build the stats line in one helper.
- **Verifier:** Confirmed.
- Also covers DEV-94: the same mislabel plus the duplicated stats template.

**DEV-59 · develop.rs header narrates history and claims develop/set publishes develop/changed, which it does not** — comment-rule · CONFIRMED · found by U27
- **Where:** `app/src-tauri/src/mutations/develop.rs:14`, `develop.rs:4-6`, `develop.rs:57`
- **What:** The header says every change publishes CHANGED, but only history.rs publishes, for undo and redo. "(this absorbs TODO #81)" and "still saves live" narrate history.
- **Scenario:** A future second sender of `develop/set` expects Develop views to repaint from `develop/changed`, and they don't.
- **Fix (recommendation):** Correct the claim (or publish), and drop the history wording.
- **Verifier:** Confirmed.

**DEV-60 · 'Hiding' the viewport leaves a visible 1x1 window at the top of the z-order and reconfigures the swapchain every time** — correctness · CONFIRMED · found by S15, P-C4 (×2)
- **Where:** `app/src-tauri/src/render.rs:273-274`, `render.rs:136-138`, `render.rs:286`, `app/src-tauri/src/main.rs:407-411`, `main.rs:483-489`, `ui/main.js:374`, `ui/main.js:1230`
- **What:** A zero rect is clamped to 1x1 with HWND_TOP and SWP_SHOWWINDOW, and the swapchain is resized and rendered. The docs say a zero size "hides" it. The child is also created WS_VISIBLE at 16x16, unpainted.
- **Scenario:** One device pixel at client (0,0) shows the swapchain colour and takes clicks on every non-Develop screen and under every overlay. Each toggle costs about 4.5 ms.
- **Fix (recommendation):** For zero sizes, post SWP_HIDEWINDOW with SWP_ASYNCWINDOWPOS and skip the resize and render. Create the child without WS_VISIBLE.
- **Verifier:** Confirmed. The user impact is one pixel.
- Also covers DEV-99: the same zero-size Rect comment mismatch.

**DEV-61 · Retrying a permanently failing viewport make logs a warning every 30 s forever** — resource · CONFIRMED · found by U24, P-C5 (×2)
- **Where:** `app/src-tauri/src/render.rs:357`, `render.rs:447-455`, `render.rs:296`, `render.rs:24-25`, `crates/pipeline/src/lib.rs:1518`
- **What:** On a machine where `Viewport::new` always fails, the idle loop retries every 30 s for the whole session, with a warning each time. The idle check also only reads the lost flag and never polls the device, so the module doc's claim that a loss is "noticed within 2 s even while nothing is drawn" is unsupported (see DEV-107).
- **Scenario:** A day on such a machine produces about 2,880 warnings and as many device-creation attempts.
- **Fix (recommendation):** Stop retrying after N failures until a message arrives, or log only when the reason changes. Either poll the device in the idle tick or fix the doc.
- **Verifier:** Confirmed. The per-retry cost is overstated when no adapter exists, because `request_adapter` fails fast.
- Also covers DEV-100: the idle check cannot see a lost device, and the retry never stops.

**DEV-62 · render.rs depends on main.rs globals for its own supersede protocol and for the edit-to-params mapping** — refactor · CONFIRMED · found by U24
- **Where:** `app/src-tauri/src/render.rs:45`, `app/src-tauri/src/main.rs:240,245,520,525,867-923`
- **What:** `apply_edit` and its helpers are used only by render.rs but live in main.rs. The OPEN_GEN protocol is split across the two files, and tests serialize on the global.
- **Scenario:** A builder changes one OPEN_GEN check and misses the other.
- **Fix (recommendation):** Move `apply_edit` to render.rs (or a develop module), and make the generation a field of Render.
- **Verifier:** Confirmed. "render.rs owns the protocol" is overstated: it is split across both files.

**DEV-63 · Every viewport resize renders twice: once before the posted move lands, again on WM_SIZE** — perf · CONFIRMED · found by S15
- **Where:** `app/src-tauri/src/render.rs:558`, `app/src-tauri/src/main.rs:376`
- **What:** A Rect renders immediately into the old-size window, then WM_SIZE triggers a second render.
- **Scenario:** Dragging the window border gives two renders per tick (about 3 ms each) and a stretched frame.
- **Fix (recommendation):** Resize without marking dirty and wait for WM_SIZE, with a timeout fallback. A position-only change needs no render.
- **Verifier:** Confirmed. At most about 3 ms per step.

**DEV-64 · orient_check labels RawImage.orientation as 'what the pipeline currently uses', but the pipeline reads EXIF** — docs-drift · CONFIRMED · found by U36
- **Where:** `crates/library/examples/orient_check.rs:5,10`, `crates/pipeline/src/lib.rs:1841`, `lib.rs:2113`, `lib.rs:2542-2548`
- **What:** The probe's labels are backwards. There is also an orphaned demosaic_half doc above `exif_orientation`.
- **Scenario:** Someone debugging a sideways CR3 blames the wrong source.
- **Fix (recommendation):** Relabel the probe and remove the orphaned lines.
- **Verifier:** Confirmed. Only an example tool is affected.

**DEV-65 · Viewport::new is a safe fn whose soundness depends on a caller guarantee about the HWND** — correctness · CONFIRMED · found by U01, P-C4 (×2)
- **Where:** `crates/pipeline/src/lib.rs:1365`, `lib.rs:1375-1381`, `app/src-tauri/src/render.rs:219-233`, `app/src-tauri/src/main.rs:1750-1753`
- **What:** It is a `pub fn` with a "# Safety contract" doc, and it calls `create_surface_unsafe`. The app also breaks the contract at shutdown: `Msg::Quit` is sent only on RunEvent::Exit, after the HWND is destroyed.
- **Scenario:** A queued render or Rect during close presents to a dead HWND and logs spurious "GPU error" and "viewport init failed" lines. In practice this is harmless.
- **Fix (recommendation):** Make it `pub unsafe fn` with SAFETY comments at the call sites, and send Quit from WindowEvent::Destroyed or CloseRequested.
- **Verifier:** Confirmed as an API soundness mismatch. The shutdown effects are rare.
- Also covers DEV-98: the same unsafe-precondition finding, with the shutdown ordering.

**DEV-66 · The max_texture_dimension_2d: 16384 request is dead: using_resolution overwrites it with the adapter's limit** — style · CONFIRMED · found by U01
- **Where:** `crates/pipeline/src/lib.rs:1399`, `lib.rs:2812`, `docs/architecture/pipeline.md:153-155`
- **What:** `using_resolution` takes all three texture limits from the adapter, so the literal 16384 has no effect.
- **Scenario:** Changing the literal does nothing.
- **Fix (recommendation):** Write `Limits::default().using_resolution(adapter.limits())` and fix the doc.
- **Verifier:** Confirmed in wgpu-types 25.

**DEV-68 · Doc comments attached to the wrong items: load_image/decode_raw, demosaic_half, speckle, load_preview** — style · CONFIRMED · found by U02, U03 (×2)
- **Where:** `crates/pipeline/src/lib.rs:1807-1812`, `lib.rs:1800-1802`, `lib.rs:2542-2545`, `lib.rs:2631`, `lib.rs:3083-3086`, `lib.rs:3722`, `lib.rs:1563`
- **What:** Doc blocks have merged onto neighbouring items:
  - load_image_with's doc merges into decode_raw's.
  - demosaic_half's doc (including the stale "Placeholder") sits on `exif_orientation`.
  - The sharpening test's doc sits on `speckle`, and the test itself has none.
  - load_preview credits the wrong function with clearing show_preview.
- **Scenario:** `cargo doc` and IDE hovers describe the wrong items.
- **Fix (recommendation):** Move each block onto its own item, drop "Placeholder", and extend the sharpening test doc.
- **Verifier:** Confirmed.
- Also covers DEV-130: the sharpening test doc sitting on `speckle`.

**DEV-69 · decode_raw opens and parses each raw three times** — perf · CONFIRMED · found by P05
- **Where:** `crates/pipeline/src/lib.rs:1826-1841`, `lib.rs:2548-2554`
- **What:** A header sniff, `decode_file` and `exif_orientation` each open the file, and the metadata is parsed twice.
- **Scenario:** Likely 2-10 ms per decode (unmeasured), plus a seek on a cold disk.
- **Fix (recommendation):** Use one RawFile and one decoder for both `raw_image` and `raw_metadata`.
- **Verifier:** Confirmed.

**DEV-72 · write_params doc says the histogram passes an identity crop and ignores the crop; it no longer does** — docs-drift · CONFIRMED · found by U02, U04 (×2)
- **Where:** `crates/pipeline/src/lib.rs:2400-2403`, `lib.rs:2480-2498`, `crates/pipeline/src/shaders/pipeline_common.wgsl:22,32-33`
- **What:** `histogram()` passes the composed orientation and the real aspect, and histogram.wgsl masks by the crop. The Params comments are also stale:
  - `vig_grain.w` is marked "unused" but is the preview flag.
  - The `geom.w` comment omits the guide bits (3-4) and the base-look bit (5).
- **Scenario:** A builder reuses `vig_grain.w`, or "fixes" the histogram back to ignoring the crop.
- **Fix (recommendation):** Rewrite the write_params doc and the Params field comments.
- **Verifier:** Confirmed.
- Also covers DEV-85: the stale Params doc comments.

**DEV-73 · The pipeline crate doc describes the early prototype scope** — docs-drift · CONFIRMED · found by R04, U01 (×2)
- **Where:** `crates/pipeline/src/lib.rs:3-6`, `lib.rs:13-31`, `lib.rs:459`
- **What:** The crate doc says "exposure/contrast … full op graph comes later". A pub fn sits above the `use` block. LoadStats is documented as timing only, but it carries the open's result.
- **Scenario:** A newcomer looks in the shell for features the pipeline already has.
- **Fix (recommendation):** Rewrite the crate doc as a short map of the passes, move the helper, and rename or re-doc LoadStats.
- **Verifier:** Confirmed.
- Also covers DEV-124: the same module-doc and LoadStats drift.

**DEV-74 · Test helpers re-implement sRGB encode, luma and the inner-region sampler several times** — refactor · CONFIRMED · found by U03
- **Where:** `crates/pipeline/src/lib.rs:3269`, `lib.rs:3499`, `lib.rs:3149`, `lib.rs:3328`, `lib.rs:3185`, `lib.rs:3206`, `lib.rs:3781`, `lib.rs:4340-4354`, `lib.rs:4422-4436`, `crates/pipeline/src/base_tone.rs:84`
- **What:** The tests repeat helpers that exist elsewhere:
  - inline copies of `srgb_encode`, one without the clamp
  - a duplicate of `luma_of`
  - three identical `inner` closures
  - two copied parity loops
- **Scenario:** A tolerance or encode change reaches one copy but not the others.
- **Fix (recommendation):** Reuse the helpers and extract `assert_half_parity`.
- **Verifier:** Confirmed. Test-only.

**DEV-76 · The Params-size test counts lines ending in 'vec4<f32>,', so a scalar field or a reordered field gets past it** — test-gap · CONFIRMED · found by U03
- **Where:** `crates/pipeline/src/lib.rs:3815`, `lib.rs:2444-2473`, `pipeline_common.wgsl:11-53`
- **What:** The test counts only `vec4<f32>,` lines, so scalar fields and field order go unchecked.
- **Scenario:** If someone adds `foo: f32,`, the test passes while the binding is undersized. That likely breaks validation and resets the viewport (not traced).
- **Fix (recommendation):** Sum the field sizes with WGSL alignment (or use naga reflection), and check field order.
- **Verifier:** Confirmed. The test is correct today.

**DEV-77 · A refused GPU allocation is logged only with eprintln (lost in release builds), and the message is wrong for the working image's denoised copy** — error-handling · CONFIRMED · found by U01
- **Where:** `crates/pipeline/src/lib.rs:409`, `lib.rs:397`, `lib.rs:1649`, `app/src-tauri/src/main.rs:5`
- **What:** The refusal goes to stderr, which a `windows_subsystem` build discards. The message names the full-res window even when the denoised working copy was refused.
- **Scenario:** On a low-VRAM GPU, NR silently stops working with no log line.
- **Fix (recommendation):** Return the error to the caller for applog, and pass a label.
- **Verifier:** Confirmed.

**DEV-78 · PipelineParams doc says fields are in UI units scaled by the shader, and that noise reduction lives in display.wgsl; both are wrong** — docs-drift · CONFIRMED · found by U01
- **Where:** `crates/pipeline/src/lib.rs:42-47`, `app/src-tauri/src/main.rs:879-908`
- **What:** `apply_edit` divides by 100 before setting the fields, and NR is `denoise.wgsl`/`DenoisePass`, not display.wgsl.
- **Scenario:** A new field is set without the /100 and reaches the shader 100x too large.
- **Fix (recommendation):** Say the fields are normalised, and point NR at `DenoisePass`.
- **Verifier:** Confirmed. The field comments next to it are correct, which limits the harm.

**DEV-80 · Flip H/V mirrors about the image centre under a fixed crop, so an off-centre crop shows the opposite side of the photo after flipping** — ux · CONFIRMED · found by U04
- **Where:** `crates/pipeline/src/shaders/display.wgsl:314-315`, `histogram.wgsl:45-46`, `ui/develop.js:630-631`
- **What:** Quarter-turns carry the crop round with them; flips do not.
- **Scenario:** Crop to the left half and Flip H. The frame shows the mirrored right half.
- **Fix (recommendation):** Mirror the crop insets and negate straighten on flip.
- **Verifier:** Confirmed. Lightroom's behaviour was not verified.

**DEV-81 · Vignette uses the whole image as its frame while the crop tool is open, so it jumps when the tool closes** — ux · CONFIRMED · found by U04
- **Where:** `crates/pipeline/src/shaders/display.wgsl:351`, `display.wgsl:288-293`
- **What:** While cropping, `t` spans the whole image, so the vignette tracks the image rather than the crop.
- **Scenario:** The user cannot judge the final vignette while adjusting a crop.
- **Fix (recommendation):** While cropping, use `(t - crop.xy) / crop.zw`.
- **Verifier:** Confirmed.

**DEV-82 · sample_raw always samples the working image even when the full-res window covers the pixel: 9 wasted samples per fragment when zoomed with sharpening on** — perf · CONFIRMED · found by U04
- **Where:** `crates/pipeline/src/shaders/display.wgsl:38`, `display.wgsl:67-74`, `pipeline_common.wgsl:181,206,254`
- **What:** The working-image sample is taken unconditionally, and the LOD-5 blur is sampled up to 3 times.
- **Scenario:** About 11 of roughly 25 samples per fragment are redundant. The 0.5-1 ms per frame on a 4K easel is unmeasured and likely lower.
- **Fix (recommendation):** Compute the LOD once and branch with `textureSampleLevel`, and fetch the LOD-5 blur once.
- **Verifier:** Mechanism confirmed. The redundant samples are cache-coherent.

**DEV-83 · mipgen drops the last row/column of odd-sized levels, so the coarse blur pyramid drifts up to 2^L-1 texels toward the right/bottom edge** — correctness · CONFIRMED · found by U04
- **Where:** `crates/pipeline/src/shaders/mipgen.wgsl:16-24`, `crates/pipeline/src/lib.rs:384`
- **What:** An odd source loses its last row or column at each level, so the level no longer spans the same uv as level 0.
- **Scenario:** For a 2732 px height, the bottom drifts about 12 px at L5 and about 44 px at L6, displacing Clarity and Dehaze near the bottom edge.
- **Fix (recommendation):** Use a bilinear or 3-tap footprint for odd sources, or pad to a multiple of 64.
- **Verifier:** The arithmetic is confirmed.

**DEV-84 · Local-contrast radii are fixed working-image LODs, so Texture/Clarity/Dehaze scale differently on JPEGs and small images** — correctness · CONFIRMED · found by U04
- **Where:** `crates/pipeline/src/shaders/pipeline_common.wgsl:127-131`, `crates/pipeline/src/lib.rs:1046-1049`
- **What:** Radii are in texels, so the same slider value gives different relative halos on different image sizes.
- **Scenario:** Clarity at LOD 5 is about 0.8% of the width on a raw and about 1.6% on a 2000 px JPEG.
- **Fix (recommendation):** Derive the LOD from image size (a per-image offset in Params), or document the behaviour.
- **Verifier:** Confirmed. No decision is recorded.

**DEV-88 · Zoom panes are not re-laid out after the frame shape changes (group/section reset, aspect preset, undo)** — correctness · CONFIRMED · found by U17
- **Where:** `ui/develop.js:1387`, `develop.js:1552`, `develop.js:606-611`, `develop.js:1710-1714`, `develop.js:633-635`
- **What:** Only the turn and "↺ all" buttons call `resetZoom()`. The other frame-shape changes leave Rust drawing the old panes.
- **Scenario:** Zoomed 2x, picking 1:1 means clicks hit-test against a layout different from the one drawn.
- **Fix (recommendation):** In pushDevelop, call `resetZoom()` whenever `frameAspect()` has changed.
- **Verifier:** Confirmed.

**DEV-89 · Profile picker shows the wrong profile while the index is pending, and a failed DCP silently falls back** — ux · CONFIRMED · found by S06
- **Where:** `ui/develop.js:1901` / `crates/pipeline/src/lib.rs:1901`, `crates/pipeline/src/color.rs:102-108,149-152`, `ui/develop.js:325-326`
- **What:** `profiles_available` omits the profile actually rendered. A DCP without a ForwardMatrix renders Camera neutral, while the requested name is saved.
- **Scenario:** On a cold start the picker reads "Camera neutral" while Adobe Standard renders.
- **Fix (recommendation):** Always include the rendered name in the list, save `res.profile`, and implement or hide ColorMatrix-only profiles.
- **Verifier:** Confirmed. The count of 14 FM-less profiles was not checked.

**DEV-90 · open_image reply handling and the frame window title are each duplicated** — refactor · CONFIRMED · found by R02
- **Where:** `ui/develop.js:313-332`, `ui/library.js:3143-3151`, `ui/library.js:3194-3200`, `ui/analysis.js:167-169`
- **What:** setProfile repeats loadDevelopPhoto's reply handling, and Analysis repeats the title logic.
- **Scenario:** A new "photo opened" step silently misses profile switches.
- **Fix (recommendation):** Add `applyOpenReply(res, path)` and `frameTitle(ctx)` helpers.
- **Verifier:** Confirmed.

**DEV-92 · A single click outside the crop rectangle collapses the crop to a 3% square** — ux · CONFIRMED · found by U17
- **Where:** `ui/develop.js:747`, `develop.js:691-695`, `develop.js:442-443`, `develop.js:752-758`
- **What:** A "new" drag starts with from == p, which is floored to 0.03 and saved on release.
- **Scenario:** Clicking away from the crop leaves a tiny square crop. It can be undone.
- **Fix (recommendation):** Start a new rectangle only after a movement threshold, and restore the crop on a no-move "up".
- **Verifier:** Confirmed.

**DEV-93 · Histogram canvas has a fixed 600x120 backing store drawn into a ~270x90 CSS box (stretched, blurry)** — ux · CONFIRMED · found by U22
- **Where:** `ui/index.html:1280`, `index.html:167-170`, `ui/develop.js:1810-1819`
- **What:** The backing store is never resized to clientWidth times DPR.
- **Scenario:** At DPR 1.75 it is scaled unevenly and looks soft.
- **Fix (recommendation):** Size the canvas from `clientWidth * DPR` before drawing, and redraw on resize.
- **Verifier:** Confirmed. The visible harm is modest.

**DEV-96 · Once a slider has focus, the arrow keys nudge it instead of stepping photos, and Develop ignores the rebindable KEYMAP** — ux · CONFIRMED · found by S05
- **Where:** `ui/library.js:3249-3252`, `library.js:189-198`
- **What:** The handler skips all inputs, including range sliders, which keep focus after a drag. Develop also hard-codes its arrow and Esc keys instead of using KEYMAP.
- **Scenario:** Drag Exposure, then press Right: an invisible nudge and a save. A rebound "Next frame" key does nothing in Develop.
- **Fix (recommendation):** Exclude `type=range` from the input check (or blur on change), and use `keyAction(e)`.
- **Verifier:** Confirmed. The save is debounced, not one per press.

**DEV-97 · Leaving Develop frees the CPU decode cache but keeps ~340 MB+ of GPU textures, and resizes the swapchain to 1x1** — resource · CONFIRMED · found by P05
- **Where:** `ui/main.js:374`, `ui/main.js:366-368`, `app/src-tauri/src/render.rs:554-563`, `crates/pipeline/src/lib.rs:1536-1540`
- **What:** The Bayer, working, denoised and window textures stay resident while the user browses elsewhere.
- **Scenario:** Likely 340 MB or more of VRAM held while browsing the Library (estimated). On an iGPU that is shared system RAM.
- **Fix (recommendation):** On a zero rect, drop the window and denoised copies, free the image after idle, and skip the configure.
- **Verifier:** Confirmed. The figures are estimates.

**DEV-101 · No GPU or software-only adapter: never surfaced in the UI; Develop says 'Open failed: viewport not ready' and the render thread retries forever** — ux · CONFIRMED · found by P-C6
- **Where:** `app/src-tauri/src/render.rs:356`, `render.rs:224-227`, `crates/pipeline/src/lib.rs:1383-1388`, `ui/library.js:3152-3156`
- **What:** The adapter state never reaches the UI. With a WARP adapter, Develop is slow and nothing explains why.
- **Scenario:** On a VM or under Remote Desktop, the user sees the raw error text.
- **Fix (recommendation):** Publish the adapter state, show a plain note in Develop, and cap the retries (see DEV-61).
- **Verifier:** Confirmed.

**DEV-102 · open_preview is unreachable from the UI, and its supersede guard is off by one** — refactor · PLAUSIBLE · found by U13, X07, R03, S05, X01, U24 (×6)
- **Where:** `app/src-tauri/src/main.rs:491-499`, `main.rs:570-575`, `main.rs:1677`, `app/src-tauri/src/render.rs:139-145,566-583`, `crates/pipeline/src/lib.rs:1522`, `docs/architecture/pipeline.md:28-33`, `docs/concerns.md:47-52`
- **What:** No UI code calls `open_preview`, so Msg::Preview, `showing_preview` and `loaded_gen` are dead. This is deliberate (concerns.md). If someone revives it and calls it after `open_image`, the `loaded_gen > gen` check would likely let a late preview cover a finished render.
- **Scenario:** A future wiring would replace the full render with the embedded JPEG and default params.
- **Fix (recommendation):** Delete it, or wire it with `>=`. Fix the open_image comment and pipeline.md either way.
- **Verifier:** Dormant on purpose. The off-by-one bites only in an order no design uses. The real drift is pipeline.md describing it as live.

**DEV-104 · Interactive opens wait on decodes running at lowered priority (priority inversion)** — perf · PLAUSIBLE · found by X01
- **Where:** `app/src-tauri/src/main.rs:532`, `main.rs:751-758`, `crates/library/src/analysis.rs:187-209`, `crates/library/src/presenter.rs:178`
- **What:** `open_image` waits up to 10 s on a below-normal prefetch, and Analysis waits on a lowest-priority chore claim.
- **Scenario:** If normal-priority load is running, a step onto a half-done prefetch could take far longer than a fresh 0.8 s decode (unmeasured).
- **Fix (recommendation):** Boost the waited-on thread, or stop waiting after about the decode time and decode directly. Re-check OPEN_GEN in the loop.
- **Verifier:** The mechanism is real; the magnitude is not measured.

**DEV-105 · develop::set rewrites the edit and marks the sidecar dirty even when the gesture changed nothing** — correctness · PLAUSIBLE · found by U27
- **Where:** `app/src-tauri/src/mutations/develop.rs:78`, `crates/catalog/src/lib.rs:681`, `lib.rs:2669`
- **What:** `develop_write` runs before the `keys.is_empty()` return, so it bumps `edited_at` and `xmp_dirty`.
- **Scenario:** A Reset on untouched values rewrites the XMP. If Lightroom just wrote it, Storylight's stale state would overwrite Lightroom's edit.
- **Fix (recommendation):** Return early when nothing changed.
- **Verifier:** Partly disputed. A slider "change" with no movement never reaches this line. Only Reset, dblclick and geometry paths do, and those also call `saveDevelop()` unconditionally. The fix alone would not stop the Lightroom-overwrite race.

**DEV-106 · While the render thread is wedged, every queued Load keeps a whole decoded raw alive (the channel is unbounded)** — resource · PLAUSIBLE · found by U24
- **Where:** `app/src-tauri/src/render.rs:154`, `render.rs:7`, `render.rs:249`, `app/src-tauri/src/main.rs:652-667`
- **What:** A timed-out open's Load stays queued and keeps its Arc of about 90 MB alive.
- **Scenario:** With a hung GPU, 20 steps would hold about 2 GB (estimated).
- **Fix (recommendation):** Use a latest-open slot or a Weak payload, or skip sending while a Load is still unanswered.
- **Verifier:** The code path is confirmed. Some Arcs are shared with the cache, and the growth needs a wedged GPU.

**DEV-109 · A decode-ahead hit still costs ~106 ms of serialized render-thread work** — sequencing · PLAUSIBLE · found by P05
- **Where:** `crates/pipeline/src/lib.rs:2028`, `lib.rs:2040-2042`, `lib.rs:1954`, `lib.rs:1982`, `lib.rs:1643-1659`, `docs/app.md:372`
- **What:** Two `poll(Wait)` calls exist only for timing, and the large textures are allocated fresh on every open.
- **Scenario:** Removing the Waits would likely save a few ms. Keeping same-size textures, or GPU-ahead staging, could save more.
- **Fix (recommendation):** Drop the timing Waits (use timestamp queries), reuse same-size textures, and correct app.md's 30-60 ms claim.
- **Verifier:** The denoised copy is not allocated on every open (NR defaults to 0 in the pipeline). The 10-30 ms estimate is unbacked. The doc claim of 30-60 ms against the measured 106 ms stands.

**DEV-110 · Denoise floors negative channels: colour NR (on by default for every raw) changes out-of-gamut colours and their brightness** — correctness · PLAUSIBLE · found by U04
- **Where:** `crates/pipeline/src/shaders/denoise.wgsl:73`, `denoise.wgsl:18,69-71,154`, `demosaic.wgsl:284-288`
- **What:** `chroma()` uses `max(c, 0)`, so a negative channel becomes 0 whenever NR is on. The comment's brightness-preservation claim is false for those pixels.
- **Scenario:** The visible B&W scenario is wrong: `tone()` floors at 0 before saturation, so default output is identical. The real effects are second-order: `raw_luma` feeding clarity and dehaze, Blacks, and the sharpen taps.
- **Fix (recommendation):** Use a sign-preserving chroma ratio, and add a negative-channel round-trip test.
- **Verifier:** The mechanism is confirmed. The headline visible effect is disputed.

**DEV-111 · Implicit-derivative ops (textureSample, fwidth) run after per-fragment early returns in fs_main** — correctness · PLAUSIBLE · found by U04
- **Where:** `crates/pipeline/src/shaders/display.wgsl:285`, `display.wgsl:317-321`, `display.wgsl:38`, `display.wgsl:163-164`, `display.wgsl:394`
- **What:** This breaks WGSL's uniformity rule. naga accepts it today; Tint would reject it.
- **Scenario:** There may be a 1 px seam at the picture edge, and a future naga release could fail the compile test. No artifact was established.
- **Fix (recommendation):** Compute derivatives before any return and use `textureSampleGrad`, or replace the early returns with a final select.
- **Verifier:** The early returns are confirmed. No visible artifact was found.

**DEV-112 · Guided-filter apply step recomputes the same bilinear weights four times per pixel and is single-threaded** — perf · PLAUSIBLE · found by U30
- **Where:** `crates/vision/src/refine.rs:276`, `refine.rs:261`, `refine.rs:26`
- **What:** `sample()` repeats its index and weight maths for each of 4 maps, reads with bounds-checked `get_pixel`, and runs on one thread.
- **Scenario:** The filter measured about 9 s per 45 MP mask. A 2-4x gain is a hypothesis.
- **Fix (recommendation):** Precompute the weights per column, and parallelise rows if the path is adopted.
- **Verifier:** The mechanism matches. It is used only by an example today.

**DEV-114 · The discrete GPU is powered from launch for the whole session (HighPerformance device made at startup, never released)** — perf · PLAUSIBLE · found by P-C5
- **Where:** `crates/pipeline/src/lib.rs:1384`, `app/src-tauri/src/render.rs:429`, `render.rs:441`, `app/src-tauri/src/main.rs:1665`
- **What:** The viewport device is created eagerly with HighPerformance and held until Quit.
- **Scenario:** On a hybrid laptop on battery, the dGPU may be kept out of D3cold (unmeasured).
- **Fix (recommendation):** Release the device after N minutes outside Develop, or create it lazily. Consider LowPower on battery.
- **Verifier:** The code matches. The power effect is unquantified, and DirectML analysis already uses the dGPU outside Develop.

### NIT

**DEV-115 · Pipeline and open-path comments narrate history (comment rule)** — comment-rule · CONFIRMED · found by U02, P05, U01, U04 (×4)
- **Where:** `crates/pipeline/src/lib.rs:2674-2677`, `lib.rs:487-489`, `lib.rs:2821-2823`, `lib.rs:1071`, `lib.rs:2490`, `crates/pipeline/src/dcp.rs:564-566,592-594,627`, `histogram.wgsl:12`, `app/src-tauri/src/main.rs:582-583,682-683`
- **What:** These comments tell the story of past behaviour ("used to", "this replaces", dated incidents).
- **Scenario:** They conflict with the rule that comments describe current behaviour only.
- **Fix (recommendation):** Reduce each to the current behaviour and its reason. Keep stated traps as constraints.
- **Verifier:** Confirmed. Note that the rule is JW's memory rule and is not written in CONTRIBUTING or STYLE in this snapshot.

**DEV-116 · DenoisePass is documented as window-only and shape() as returning three values** — naming-drift · CONFIRMED · found by U03, U01, U04 (×3)
- **Where:** `crates/pipeline/src/lib.rs:590`, `lib.rs:661-668`, `lib.rs:1658`, `denoise.wgsl:1`
- **What:** The pass also runs on the working image, and `shape()` returns 4 values: two of them are ring weights, not a spacing.
- **Scenario:** A test passes a spacing where the shader expects a ring weight.
- **Fix (recommendation):** Fix both docs.
- **Verifier:** Confirmed.

**DEV-118 · Develop history labels and conflict 'paths' expose internal field names** — ux · CONFIRMED · found by U27
- **Where:** `app/src-tauri/src/mutations/develop.rs:102-116`, `develop.rs:139`, `history.rs:243`, `pile.rs:221-225`
- **What:** Labels read "Temp", "Encrisp" and "Rotate quarters", and a crop shows as four settings. A pile reorder is labelled "Move 1 frame into pile".
- **Scenario:** The activity log says "undo: Temp".
- **Fix (recommendation):** Map keys to their UI labels, fold the crop keys together, and label a reorder "Reorder pile".
- **Verifier:** Confirmed.

**DEV-119 · Render's doc says 'Cloneable', but it implements no Clone** — style · CONFIRMED · found by U24
- **Where:** `app/src-tauri/src/render.rs:167-170`
- **What:** The struct has no Clone derive or impl.
- **Scenario:** `render.clone()` fails to compile.
- **Fix (recommendation):** Implement Clone (Sender is Clone), or drop the word.
- **Verifier:** Confirmed.

**DEV-120 · spawn() calls expect() on thread creation inside the fallible startup path** — error-handling · CONFIRMED · found by U24
- **Where:** `app/src-tauri/src/render.rs:253`, `app/src-tauri/src/main.rs:1665`
- **What:** A failed thread spawn panics instead of going through `STARTUP_ERROR`.
- **Scenario:** Under resource exhaustion at startup, the app panics in setup.
- **Fix (recommendation):** Return Result and use `?`.
- **Verifier:** Confirmed. Very rare.

**DEV-121 · Extra histogram waiters get the literal "superseded" (the open's SUPERSEDED string), and the comment says the UI re-asks, which it doesn't** — style · CONFIRMED · found by U24
- **Where:** `app/src-tauri/src/render.rs:511-519`, `ui/develop.js:1798-1806`, `app/src-tauri/src/main.rs:525`
- **What:** The comment is wrong (the UI never re-asks), and the literal duplicates the SUPERSEDED constant. It is harmless because the first waiter draws the current histogram.
- **Scenario:** A reader trusts a re-ask that never happens.
- **Fix (recommendation):** Make HistogramData Clone and answer every waiter, or reword the comment and use the constant.
- **Verifier:** Confirmed.

**DEV-122 · Params latency covers the whole batch (place, loads), but the UI shows it as 'core render' time** — naming-drift · CONFIRMED · found by U24
- **Where:** `app/src-tauri/src/render.rs:665`, `render.rs:159`, `render.rs:546`, `ui/develop.js:1772`
- **What:** `ms` is measured from the start of the batch, so it includes any Load or placement in that batch.
- **Scenario:** The stats line shows "Render: 95 ms core" for a 3 ms render.
- **Fix (recommendation):** Time only `t.render()`, or rename the field and label.
- **Verifier:** Confirmed.

**DEV-123 · Test doc comments and assert messages cite review history ('review of c6e3b72 #1')** — comment-rule · CONFIRMED · found by U24
- **Where:** `app/src-tauri/src/render.rs:866,880,910,918,931,948,961,986,1004,1024`, `render.rs:1`
- **What:** Provenance tags in test comments, and a reference to the closed TODO #166(a).
- **Scenario:** History that belongs in commit messages.
- **Fix (recommendation):** Drop the tags.
- **Verifier:** Confirmed.

**DEV-125 · MIP_LEVELS doc claims headroom above Clarity's LOD 5, but Dehaze samples LOD 6, the top level** — style · CONFIRMED · found by U01
- **Where:** `crates/pipeline/src/lib.rs:1041-1044`, `pipeline_common.wgsl:131`
- **What:** The doc claims headroom that does not exist: Dehaze already samples the top level.
- **Scenario:** Raising LOD_ATMOSPHERE silently clamps.
- **Fix (recommendation):** Name LOD_ATMOSPHERE as the constraint, or assert the relationship.
- **Verifier:** Confirmed.

**DEV-126 · upload_ms times only the CPU staging copy; the real Bayer transfer is counted in demosaic_ms** — naming-drift · CONFIRMED · found by U02
- **Where:** `crates/pipeline/src/lib.rs:1979`, `lib.rs:2158`, `app/src-tauri/src/main.rs:680-682`
- **What:** `write_texture` only stages the data. The actual transfer lands in the next timed Wait.
- **Scenario:** A slow upload shows up as a "gpu demosaic" warning.
- **Fix (recommendation):** Rename the field to `stage_ms`, or relabel the log line.
- **Verifier:** Confirmed.

**DEV-127 · Test comments narrate old bugs and fixes (comment rule)** — comment-rule · CONFIRMED · found by U03
- **Where:** `crates/pipeline/src/lib.rs:3447`, `lib.rs:4012-4015`, `lib.rs:4285`, `lib.rs:4417-4421`, review tags at `lib.rs:3162,3173,3195,3463,3482,3570`
- **What:** Comments such as "no longer clamps" and "without the fix", plus review SHA tags.
- **Scenario:** These conflict with the comment rule.
- **Fix (recommendation):** Rewrite them in the present tense and drop the tags.
- **Verifier:** Confirmed. The same caveat as DEV-115 applies: the rule is not written in CONTRIBUTING.

**DEV-128 · Comments narrate history (old sections, old bugs, tracker numbers) against the comment rule** — comment-rule · CONFIRMED · found by U17
- **Where:** `ui/develop.js:1604`, `develop.js:60-62`, `develop.js:230-231`, `develop.js:321-324`, `develop.js:1085-1090`, `develop.js:1152`, `develop.js:1639-1640`, `develop.js:1733-1736`, `develop.js:1745-1749`
- **What:** Comments such as "used to lose", "this was TODO #81" and "the whole bug".
- **Scenario:** These conflict with the comment rule.
- **Fix (recommendation):** State the current reason in each.
- **Verifier:** Confirmed. 1590-1593 is mostly a legitimate trap note.

**DEV-129 · Live-tests parity labels cpp != 1 as 'not Bayer', yet X-Trans .raf files (cpp 1) are listed and run** — naming-drift · CONFIRMED · found by U03
- **Where:** `crates/pipeline/src/lib.rs:4393`, `lib.rs:4366`, `crates/pipeline/live-tests/README.md:16`
- **What:** X-Trans files have cpp 1, so they run the 2x2 parity check, contradicting both the label and the README.
- **Scenario:** A Fuji file dropped into live-tests is checked when the README says it is skipped.
- **Fix (recommendation):** Skip with `!is_bayer_2x2`, or deliberately keep X-Trans and fix the label and README.
- **Verifier:** Confirmed.

**DEV-131 · Stale references in doc comments: ensure_look, the 'never read' ImagePlane.texture, allocate_window's panic rationale, and the 6/8 orientation note** — style · CONFIRMED · found by U01
- **Where:** `crates/pipeline/src/lib.rs:865`, `lib.rs:1145-1148`, `lib.rs:341-345`, `lib.rs:392`, `lib.rs:1154-1155`, `lib.rs:1563`
- **What:** Several docs are stale:
  - `ensure_look` should be `upload_look`.
  - `ImagePlane.texture` is marked never read, but `ensure_denoised` reads it.
  - The error-scope rationale sits on the wrong function and still talks about panicking.
  - The orientation note says 6/8, but the code handles 5-8.
- **Scenario:** Someone trusts "never read" and breaks NR.
- **Fix (recommendation):** Correct each one, and drop `allow(dead_code)`.
- **Verifier:** Confirmed.

**DEV-132 · Denoise spatial falloffs are unexplained magic numbers (/4.5 and /8.0)** — style · CONFIRMED · found by U04
- **Where:** `crates/pipeline/src/shaders/denoise.wgsl:127`, `denoise.wgsl:95`
- **What:** Two unnamed sigmas (1.5 photosites and 2 taps), in a file whose other constants are documented.
- **Scenario:** A reader cannot tell what they were tuned against, or that one is in taps.
- **Fix (recommendation):** Name them and state their units.
- **Verifier:** Confirmed.

**DEV-133 · Shader comments point to a nonexistent pipeline.rs, and the LOD 'headroom' claim is stale** — docs-drift · CONFIRMED · found by U04
- **Where:** `crates/pipeline/src/shaders/pipeline_common.wgsl:3`, `pipeline_common.wgsl:124-126`, `display.wgsl:5`, `crates/pipeline/src/base_tone.rs:76`
- **What:** Cross-references point to a pipeline.rs that doesn't exist and to a `base_tone_rgb` that doesn't exist, and they mention "two radii with headroom".
- **Scenario:** Readers are sent to missing files.
- **Fix (recommendation):** Point to lib.rs `display_pipeline` and `HistogramPass::new`, and to `rgb_tone`/`display_encode`.
- **Verifier:** Confirmed.

**DEV-134 · refine::colour_key uses Rec. 601 luma weights where the rest of the codebase uses Rec. 709** — style · CONFIRMED · found by U30
- **Where:** `crates/vision/src/refine.rs:204`, `refine.rs:216`, `crates/library/src/subjects.rs:472`, `crates/library/src/blown.rs:47`
- **What:** Inconsistent luma weights, and a missing blank line before the `work_size` doc.
- **Scenario:** A small shift in which pixels count as "bright". The effect on the 0.01 floor is speculative.
- **Fix (recommendation):** Use Rec. 709 and add the blank line.
- **Verifier:** Confirmed. Example-only code.

**DEV-135 · Stale or misleading docs in segment.rs: Scores::Probs and Semantic::open** — comment-rule · CONFIRMED · found by U30
- **Where:** `crates/vision/src/segment.rs:57`, `segment.rs:175`, `segment.rs:83`
- **What:** The Probs doc contradicts group_probs's normalisation. Semantic::open's doc says dims are fixed to `size`, but it uses the separate `dims` argument.
- **Scenario:** A size and dims mismatch fails silently.
- **Fix (recommendation):** Reword both docs, or derive dims from size.
- **Verifier:** Confirmed.

**DEV-136 · Misplaced or stale comments: orphaned 'Every develop control' doc, `null` for an empty string, a stale resetDevelop doc** — style · CONFIRMED · found by U17
- **Where:** `ui/develop.js:4-7`, `develop.js:197`, `develop.js:1731-1735`, `develop.js:1271-1273`
- **What:** The row-schema doc sits on the wrong item, the "Free" value is `""` not `null`, and resetDevelop has two docs, one of them wrong.
- **Scenario:** A check for `cropAspect === null` never matches.
- **Fix (recommendation):** Move and correct each one.
- **Verifier:** Confirmed.

**DEV-137 · Undefined token var(--fg) and fallbacks that differ from the defined tokens** — style · CONFIRMED · found by U22
- **Where:** `ui/index.html:497`, `index.html:503`, `index.html:501`, `index.html:1139`
- **What:** `--fg` is undefined, so the colour inherits. Two fallback values also differ from the defined `--accent` and `--panel`.
- **Scenario:** The controls take the wrong colour outside the aside, or after a token rename.
- **Fix (recommendation):** Use `var(--text)` and drop the fallbacks.
- **Verifier:** Confirmed. Inheriting (not the UA colour) is what happens today.

### Already tracked, still true

- **DEV-2** · Holding an arrow key in Develop starts one full raw decode per key repeat, and superseded decodes are never cancelled · TODO #166(a) (still open) · CONFIRMED. The finders estimated about 30 decodes per held second. The verifier puts it nearer 15, with memory around 1.5-3 GB and the landing frame decoding seconds late. Fix: one newest-wins decode worker or a 1-2 permit semaphore, plus a held-key throttle.
- **DEV-6** · The CR3 "header only" metadata read actually reads the whole compressed raw (rawler's dummy decode) · TODO #186 (listed there as unconfirmed; it now sits only in docs/old) · CONFIRMED from rawler source, not measured. The import pass is HIGH (about 80 GB read for 1,797 raws). The Develop-open part is LOW (page cache). The "milliseconds" comments and the DECISIONS entry are wrong.
- **DEV-11** · The histogram does all 11.6 MP × 4 atomicAdds on 1024 global buckets, about 96 ms of render-thread blocking per refresh · TODO #166(c) · CONFIRMED (96-220 ms measured). The split between atomic contention and readback cost is unmeasured.
- **DEV-13** · `develop_save` is a synchronous command on the window thread and waits on the catalog writer mutex · TODO #166(d) · CONFIRMED. The long stall needs a coincident sidecar seed. Also covers DEV-21 (`develop_save` repeats the `develop/set` write on every gesture; TODO #166(d)), CONFIRMED: drop `develop_save` at gesture sites and route the rest through a bus request.
- **DEV-16** · Decode-ahead's "below-normal" priority doesn't apply: rawler's CRX decode runs on rayon's global pool at normal priority · related to TODO #166(a) · CONFIRMED. The magnitude is probably smaller than claimed. The thumb sweep also never lowers its priority.
- **DEV-19** · "A histogram never holds up a frame" is not true: the ~96 ms readback blocks any frame that arrives while it runs · TODO #166(c) · CONFIRMED. The new part is the misleading comments at render.rs:18-19 and :490.
- **DEV-20** · X-Trans, four-colour and monochrome raws are silently demosaiced as a 2x2 Bayer quad · DECISIONS-TO-REVIEW (Bayer plane kept on GPU) and pipeline.md:250 · CONFIRMED. RAF files actually fail the header guard with a misleading error. The silent false colour hits Monochrom, X-Trans and four-colour DNGs. Also covers DEV-31 (the same issue, with only the zoom path checking the CFA and no refusal test; the monochrome-panic sub-claim was refuted).
- **DEV-67** · The full-resolution window pan rebuild reallocates two textures and redoes the whole window · REVIEWS-WANTED zoomres note · CONFIRMED. Likely tens of ms per margin crossing. The DECISIONS rationale "one compute dispatch" is inaccurate.
- **DEV-70** · The histogram reads the un-denoised working image · TODO #78 and REVIEWS-WANTED · CONFIRMED. Also covers DEV-71 (the histogram is not "exactly what's on screen"; the new part is the overclaiming comments at pipeline_common.wgsl:4-6 and 259-261).
- **DEV-75** · The `denoise_pass_timing` doc says the pass is submitted from the window thread, but the render thread owns the Viewport now · TODO #166(a) (done; the comments were not updated) · CONFIRMED.
- **DEV-79** · Colour-NR ring spacing rounds half-to-even on a raw's working image (rings at 2/4/4 photosites), contradicting the "matches across the switch" comment · TODO #78 and REVIEWS-WANTED 8394f13 · CONFIRMED. The rings fade in above Color 25.
- **DEV-86** · The sky colour key leaves the mask unchanged on skies darker than ~0.32 luma · TODO #176 and REVIEWS-WANTED masking trial · CONFIRMED. Example-only today.
- **DEV-87** · Unchecked shapes and sizes panic in segment.rs and refine.rs · TODO #176 · CONFIRMED. Not reachable from the app today.
- **DEV-95** · Stepping photos in Develop or Analysis writes a recents row and re-reads the raw header on every keypress · TODO #166(d) · CONFIRMED.
- **DEV-107** · The idle lost-device check probably cannot see a driver reset, because nothing polls the device while idle · REVIEWS-WANTED render thread notes · PLAUSIBLE (not checked in wgpu source). See DEV-61.
- **DEV-113** · Re-entering Develop with a different photo can show the previous photo for a frame · TODO #166(a) ("not checked") · PLAUSIBLE.
- **DEV-117** · Encrisp becomes `dehaze_adaptive` and temp becomes Temperature, so slider keys don't match the pipeline or interop names · CODE-REVIEW-FINDINGS #35 (related) · CONFIRMED.
