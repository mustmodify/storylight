# HDR merge — implementation plan (work order for the dev agent)

**Status:** v1.3 (2026-09-05; v1.2 plus the WP3 spike design's four amendments, hdr-wp3-spike-design.md §10; v1.2 was v1.1 plus JW's rulings on the review's changes). Written by the design agent for the implementing
agent. The *design* is @docs/design/hdr-merge.md (read it first; this document
does not repeat it) and @docs/SPEC.md §8. This document says **what to build,
in what order, in which files, and how we will know each step is done.** Where
it conflicts with hdr-merge.md, this document wins (it is newer and carries
JW's 2026-09-05 decisions).

Rules that apply to every work package: @CONTRIBUTING.md §1 (worktree under
`%USERPROFILE%\storylight-wt\`, branch `wt/<name>`), §2 (claim the todo, take the
build lease), §5 (run what you changed), §6 (say exactly what is true).
Build under the landing flow in CONTRIBUTING §1 (two builds at once, cold/warm lease; the one-cargo rule is retired, 2026-09-12).

Test material: `<photo library>\<collection>\Juniper Picnic 91, 2026` — 161 files, 40
R5 sets of `CR3, CR3, CR3, JPG` (`_T1A5811..5814`, `5815..5818`, ...). Also
`<photo library>\<collection>\Cedar Market 54` (`_T1A2952..2955`, plus a
Lightroom `_T1A5937-HDR.dng`-style merged DNG in the folder's parent shoot).

## Decisions added 2026-09-05 (JW), on top of hdr-merge.md §2

| # | Decision | Consequence |
|---|---|---|
| D1 | **Undo of a merge removes the entire merge**: the output file is **permanently deleted** (JW, 2026-09-05: "undo can delete a merge" — not the Recycle Bin), its catalog rows and recipe go with it, the stack loses the member. Before deleting, a confirm: **"Are you sure? This can't be undone."** with a **"Don't show this again"** checkbox (JW: "you can add a 'are you sure? Can't be undone. Click here to not see this again' message if you want. If so, that configuration option needs to be exposed in config (under the gear)"). The choice is a setting under the gear (Settings), confirm **on by default**, so it can be turned back on. Cancelling the confirm leaves everything in place. Redo re-runs the merge from the recipe. A merge whose Base is in no stack records no history entry, so it cannot be undone (its file stays; delete it by hand). | WP4; the merge is one history entry, not a chain of region edits followed by a "create file" step. Region edits *inside* the merge screen are their own undoable entries while the screen is open. |
| D2 | **Refine Region splits into 5 or fewer pieces**, along existing tile boundaries. A region with ≤1 tile cannot be refined (control disabled, with the reason). Splitting alone must not change the output: children inherit the parent's settings. | WP4 (editor). |
| D3 | **Include has an observable floor.** Include means "this source participates wherever its pixels are usable", with a guaranteed minimum share (engine constant, start at 15% of the usable weight budget at each pixel where the source is usable; document the constant). It is never 100%, never a fixed user percentage. The sidebar shows the resulting typical share so the user can see Include did something. Where the source is unusable (clipped/ghosted) Include does nothing and the sidebar says so. | WP4; closes the "Include computes to 0.3% and looks identical to Auto" hole. |
| D4 | **Upgrade rawler 0.6 → 0.8.0 first.** Measured 2026-09-05: a minimal decode-one-raw release exe goes 4.67 MB → 6.81 MB (+2.1 MB, jxl-oxide); 0.8 drops tokio/futures/async-trait (143 → 127 crates). JW: size is acceptable; dev caches, regressions and "prod" are non-concerns at this stage. | WP1. Also the only path to (a) reading Lightroom's JPEG-XL HDR DNGs and (b) opening our own float DNG in Storylight — the spike's acceptance test (WP3 step 4) depends on it. |
| D5 | **The spike's "opens in StoryLight" check is a dependency, not an assumption.** Today `orientation_of` / `fingerprint_one` treat anything rawler cannot decode as undecodable. The spike cannot pass until WP1 lands. | Order WP1 before WP3. |
| D6 | Bracket-aware clustering (WP2) is a **prerequisite** for the merge screen's entry point ("Merge HDR..." on a bracket in an open stack). It is not done; the display-time `fuseBrackets` stopgap is harmful and is removed in WP0. | Order WP0 → WP2 before any merge UI. |

## Order and sizing

```
WP0  land the bracket/stack work already on wt/hdr, remove fuseBrackets ~½ day
WP1  rawler 0.8.0 upgrade; Lightroom HDR DNG becomes readable           ~1 day
WP2  bracket-aware clustering (Phase 1 of hdr-merge.md §6)             ~2 days
WP3  engine spike: align 3 raws → float DNG, time-boxed                 3 days, hard stop
WP4  merge screen: shell → Automatic → Eligibility → Contribution       after WP3 report
```

WP0 and WP1 are independent of each other (separate worktrees allowed, but
two builds at once, CONTRIBUTING §1). WP2 needs WP0. WP3 needs WP1. WP4 needs WP2 and the
WP3 report. Stop after WP3 and report; JW decides whether WP4 proceeds as
designed.

---

## WP0 — Land what exists; remove the stopgap

**Why.** The bracket/stack-view work (`library_cmds.rs`, `main.rs`,
`crates/library/src/lib.rs`, `ui/index.html`, `ui/library.js`, new
`crates/library/src/brackets.rs`, `docs/design/hdr-merge.md`) is committed but
unreviewed, unbuilt and unstaged. `fuseBrackets` (ui/library.js ~205) chains
draft stacks that share a bracket: measured on Juniper Picnic 91 it turns 41
capped stacks into 3 stacks of 4, 20 and 137.

**Steps.**
1. **The work is already in a worktree**: `%USERPROFILE%\storylight-wt\hdr`,
   branch `wt/hdr` (snapshot a6801aa, plan b92b23c). Main is clean. Work
   there; do **not** stash in main or create a second branch. Claim #513, take
   the build lease (CONTRIBUTING §2).
2. Delete `fuseBrackets` and its three call sites (`loadBrackets`,
   `renderCollectionLive` ~1095, `renderCollection` ~1553). Keep `loadBrackets`,
   `bracketMap`, `bracketOf`, `isIgnored`, `stackSheets`' bracket cover,
   `drawerFrames`' collapse, the badge, `withBracketMates`.
3. Fix the two open stack-view review findings noted in hdr-merge.md §7:
   M/L sizes equal S for small stacks; resize bar while full-height saves a
   hidden height.
4. `cargo test -p storylight-library` (the 8 bracket tests, `grouping_key_tests`
   cap tests must pass). `node --check ui/library.js`. Build, open Sunrise July
   30, confirm: stacks ≤12 again, badge still shows in an open stack, cover is
   the mid-exposure raw where a whole set is in one stack.
5. Commit on `wt/hdr` with the message body explaining what fuseBrackets did
   and why it is gone. Stage and send the Code Reviewer "STAGED wt/hdr = <sha>"
   with what was verified and how (CONTRIBUTING §1 "Landing through staging").

**Accept.** Main checkout clean; tests green; no stack over 12 on Sunrise July
30; no reference to `fuseBrackets` remains (`grep -rn fuseBrackets ui/` empty).

---

## WP1 — rawler 0.8.0

**Why.** D4/D5. rawler 0.8.0: `rust-version = 1.89` (we are on 1.97.1), LGPL-2.1
unchanged, adds `jxl-oxide`, `memmap2`, `num`, `zerocopy`; its DNG writer
(`dng/writer.rs`) writes `RawImageData::Float` uncompressed with
`SampleFormat = 3` (IEEE float), which is what WP3 needs.

**Steps.**
1. Worktree `rawler08`. In all four `Cargo.toml` (`crates/{library,ingest,cli,pipeline}`)
   set `rawler = "0.8"`. `cargo update -p rawler`.
2. Fix API breaks. Known: `rawler::analyze::extract_thumbnail_pixels(p, Default::default())`
   now takes `&RawDecodeParams` → `&Default::default()`
   (`crates/ingest/src/lib.rs:423, 540`). Grep every `rawler::` use (74 sites,
   17 files: `cargo build --workspace --all-targets` will list the rest —
   `get_decoder`, `raw_metadata(&mut rf, Default::default())`, `decode_file`,
   `RawFile::new`, the DNG writer/convert types used by anything in `pipeline`).
   Examples under `crates/*/examples` must compile too (`--all-targets`).
3. `cargo test -j 2 --no-fail-fast --workspace`. Compare the failure list with
   main's *before* the bump (run it on main first; the project has known
   pre-existing failures — do not attribute them to the upgrade).
   No old-vs-new decode comparison or cache-version bump is required (JW,
   2026-09-05: "decoder check: I don't care don't go through that extra
   work"). Caches keyed on decode output may mix 0.6 and 0.8 results; that is
   accepted at this stage.
4. Decode checks, in `crates/ingest/examples/dng_sweep.rs` or a new tiny example:
   - every `.CR3` in Juniper Picnic 91 still decodes (dims and orientation equal
     the catalog's stored values);
   - a Lightroom `-HDR.dng` (DNG 1.7, JPEG XL, 16-bit half-float LinearRaw) now
     decodes: report dims, `cpp`, data type, and whether
     `extract_thumbnail_pixels` returns something. If 0.8 decodes it, remove
     `is_unreadable_output` from `brackets.rs` and flip test
     `a_lightroom_merged_dng_is_ignored_not_counted_and_never_merged` to expect
     `Role::Result` with `size == 5`; delete `Role::Ignored` only if nothing
     else needs it (the UI's `isIgnored` then returns false everywhere and can
     stay as a no-op or go). If 0.8 does **not** decode it, say so with the
     error and leave `Ignored` in place — do **not** start a JPEG-XL project.
5. Note the exe size before/after (`app/src-tauri/target/.../storylight.exe`),
   one line in the commit message.
6. Open the app; open Juniper Picnic 91 and the April 24 folder; confirm thumbnails,
   Develop and the contact sheet still work on CR3 and JPG. If the Lightroom
   DNG decodes, confirm it gets a thumbnail (today it is a grey tile) and that
   `orientation_of` (`crates/ingest/src/lib.rs:563`) no longer marks it bad.
   **Also run an import**: the ingest copy/verify and delete-from-card paths
   use rawler for thumbnails and orientation. Import a few CR3+JPG from a
   folder standing in for a card to a temp destination; confirm the import
   grid's thumbnails are oriented, verify passes, and (on the temp copy only)
   the delete-after-verify path still works.

**Accept.** Workspace builds with `--all-targets`; test failures ⊆ main's;
every CR3 decodes as before; import check done; a written
verdict on the Lightroom DNG (decodes / does not, with error); exe size delta
recorded.

---

## WP2 — Bracket-aware clustering (hdr-merge.md §6 Phase 1)

**The problem precisely.** `cluster_items` (`crates/library/src/lib.rs:700`)
clusters by look; the dark/normal/bright exposures of one set look different
and land in different stacks (every one of Sunrise's 40 sets is split 3–4 ways
today). Also `fingerprint_one_inner` (lib.rs:663) sets `Frame.epoch` from the
file **mtime**; bracket detection needs EXIF capture time and metered EV
(`ExifFacts` → `rawcheck::ev100`), which `read_exif_under` (lib.rs:619) only
produces in a later background pass. The camera's JPG has an mtime seconds
after its raws, so mtime is not even a safe proxy for ordering.

**Design (do this; the alternatives were considered and rejected in
hdr-merge.md §6).**

1. **Read capture facts during fingerprinting.** In `fingerprint_one_inner`,
   call `storylight_ingest::capture::read_exif(p)` (header-only, no pixel
   decode; it is what `read_exif_under` uses) and set `Frame.epoch` /
   `Frame.captured` from `ExifFacts.captured_at` when present, mtime otherwise.
   Add to `Frame` (or to the `(Frame, Signature)` tuple — prefer a third field
   on the tuple rather than growing the serialised `Frame`): `raw: bool`,
   `ev: Option<f64>`. Cost: one extra header read per file per scan; measure it
   on Sunrise (161 files) and state the number. If it exceeds ~1 ms/file on a
   warm cache, cache `ExifFacts` next to the signature in the on-disk
   signature cache (`cached_signature`, keyed by path+mtime+len already).
   The read runs **inside the existing fingerprint task** on the index pool,
   never on a command's window thread (CONTRIBUTING §6b).
   **Say whether the signature cache key changes.** If the epoch is stored
   with the cached signature, an old cache would keep serving mtime epochs;
   either the epoch is not cached (re-read each scan) or the cache entry gets
   a version and old entries are refreshed. State which.
   **This changes time order for every collection, not just bracketed ones**:
   `Frame.epoch` is what `cluster_items` sorts by and gaps are measured on, so
   draft stacks re-form on the next scan. Accepted (JW, 2026-09-05: "It's ok to
   reshape draft stacks. Camera capture time is better"); no before/after
   comparison is required.
2. **Detect before clustering.** At the top of `cluster_items`, build
   `brackets::Shot`s from the items and call `brackets::detect(&shots, 2, 1.0)`
   (the same constants `library_brackets` uses — pull them into one `pub const`
   pair in `brackets.rs` so the two call sites cannot drift).
3. **Cluster brackets as units.** Collapse each bracket to one pseudo-item:
   the **Base** frame's `Frame` and `Signature`, with the full member list
   attached. `Ignored` frames (if `Role::Ignored` still exists after WP1) and
   frames in no bracket stay single items. Run passes 1 and 2 unchanged over
   the collapsed list, with **`MAX_STACK` counting units** (so a stack of 12
   brackets holds 48 files — that is intended: 12 pictures). The `IDENTICAL`
   escape hatch compares unit signatures (Base to Base). After pass 2, expand
   every unit back to its members before `build_grouping`, sorted by epoch.
4. **Stored stacks.** `apply_stored` (`library_cmds.rs:203`) applies splits,
   merges and kept stacks after clustering. A user split that lands *inside* a
   bracket must not be honoured silently: in `lib::split_grouping` (or a
   wrapper), when the split point falls between two members of one bracket,
   move the whole bracket to the side its Base is on, and log one `applog::proc`
   line. Existing **draft** stacks are re-derived, so they self-heal on the next
   scan. Existing **kept** stacks that split a bracket: leave them (JW makes kept
   stacks by hand; do not rewrite his work), but surface it: the stack tile
   shows the badge with a "split" marker (see 6) and the tooltip names the
   other stack.
5. **Partial snapshots.** `scan_collection_into` (lib.rs:517) clusters live
   during a scan. A bracket whose members are not all fingerprinted yet will be
   detected as a smaller run or not at all; that is acceptable mid-scan because
   `detect` is re-run on every snapshot and the final result is the same
   function over the complete set (the existing design). Write a test proving
   a bracket seen two-frames-at-a-time ends up whole in the final clustering.
6. **Collection stack tile.** The `HDR 3+1` badge exists only in the open stack
   (`bracketBadge`). Show it on the collection's stack tile when the cover is a
   bracket Base; when the stack holds several brackets show `HDR ×N`. Reuse
   `.bracket-badge` CSS; top-centre like the drawer.
7. **Remove the UI-side reliance.** `stackSheets` and `drawerFrames` keep
   working from `bracketMap` for display; nothing in the UI should ever regroup.
   `library_brackets` stays as the UI's source of roles (or return the tags as
   part of the grouping payload if that is simpler — one source of truth either
   way; say which).

**Tests (in `crates/library/src/lib.rs` `grouping_key_tests` and
`brackets.rs`).**
- A bracket whose wings' signatures are each closer to a *different* neighbouring
  run than to each other still lands in one stack (the straddle case).
- `MAX_STACK` counts units: 13 brackets of 3 identical-looking sets → two
  stacks; 12 brackets → one stack of 36 files.
- Mixed: 10 brackets + 5 loose frames all look-alike → cap applies to the 15
  units.
- Partial-snapshot test from step 5.
- A split inside a bracket moves the bracket whole (step 4).

**Accept (run it, paste the numbers in the commit/PR).** On Juniper Picnic 91:
0 of 40 brackets span two stacks (count with a script over the `stacks` table or
the `library_groupings` payload); every stack cover is a Base; stack sizes in
files are multiples consistent with ≤12 units; a cold first open (delete the
collection's catalog rows first) groups correctly before the EXIF pass finishes;
the scan's total time within 10% of before (state both numbers). Known limit,
not a failure: in an incremental scan (`skip` = files already in a stack) a
bracket whose members were stacked earlier clusters a late-arriving member alone,
as any late file does today; a Reset rescans everything (hdr-wp2-clustering.md
§2.6).

---

## WP3 — Engine spike (time-boxed: 3 working days, then report regardless)

**Goal.** One real aligned RAW HDR merge of one Sunrise bracket, written as a
float DNG that opens in Storylight (post-WP1; "opens in Storylight" means the
CPU half-size path after the float branch in `demosaic_half_with`: slcli,
contact sheet, stats; the GPU Develop view is WP6) and in one independent raw
developer (RawTherapee or darktable; Lightroom if JW has it open). This decides
whether WP4's engine design is feasible. **No UI.** A CLI subcommand or an
example binary in `crates/pipeline/examples/hdr_spike.rs` is the deliverable.

**Inputs.** `_T1A5811.CR3`, `_T1A5812.CR3`, `_T1A5813.CR3` (Base/Wing/Wing per
`brackets::detect`; take roles from it, do not hard-code). Then at least two more
sets from the same folder, chosen for motion (water, leaves) and for blown sky.

**Steps.**
1. Decode all three with rawler 0.8 to the sensor plane (no demosaic yet;
   `rawler::decode_file`). Black/white levels and WB from the raw metadata.
2. **Exposure normalise in linear sensor space**: scale each frame by
   `E_i = lin_i · 2^(ev_i − ev_base)` (a darker frame has the higher EV, so it is
   scaled up) using `rawcheck::ev100` (shutter × aperture × ISO).
   ISO must enter exactly once. **Hypothesis to verify, not a given:** the R5
   CR3 sensor values rawler returns are already ISO-gained (so ISO belongs in
   the normalisation). Test it: after normalisation, the median of unclipped
   mid-grey pixels must agree across frames within 0.1 EV; if a set with
   varying ISO fails that while a fixed-ISO set passes, the hypothesis is
   wrong and ISO is being counted twice. Print the three numbers per set and
   state the verdict.
3. **Align** on a demosaiced luminance proxy (half-size superpixel demosaic is
   fine for alignment): translation only, median-threshold-bitmap (SPEC H-3),
   Base is the reference. Report the shift per wing in pixels. If any shift
   exceeds 64 px, say so and merge unaligned for the report.
4. **Weight and merge** per pixel on the Bayer plane (keep it raw; demosaic the
   result once): weight = well-exposedness (hat function on normalised value,
   zero when clipped in the source) × noise-optimal factor (∝ exposure time,
   SPEC H-4). Deghosting: where a wing's normalised value disagrees with Base by
   more than `k·σ(noise)` after alignment, drop the wing's weight to zero (Base
   wins) — this is the "Use reference only" rule and is enough for the spike.
   Clipped-everywhere pixels take the darkest frame's value and are flagged.
5. **Write a float DNG** with rawler 0.8's writer: `RawImageData::Float`,
   uncompressed, LinearRaw or CFA as decided (CFA keeps the file small and lets
   the Develop pipeline demosaic as usual; prefer CFA if the writer supports a
   float CFA — check, and say). **`DngCompression::Uncompressed` is required**
   (`Lossless` converts the floats to u16 silently); the file is about 180 MB
   and WP6 decides on half-float/Deflate. Carry over EXIF (make, model, lens, Base's
   capture time, GPS if present) and the colour matrices from Base. Name it
   `<Base stem>-SL-HDR.dng` (never `-HDR.dng`: that is Lightroom's name and we
   never overwrite it; if the name exists, append `-2`). **The spike writes to
   a scratch folder outside the library** (a path argument, default under the
   scratchpad/temp dir): tools never write into a collection (#207), and a
   spike that leaves DNGs in Juniper Picnic 91 is a cleanup JW did not ask for.
   Writing next to the sources is a WP4 decision, taken together with the
   auto-stack.
6. **Verify**: open in Storylight (thumbnail, Develop); open in RawTherapee or
   darktable; A/B against the camera's `_T1A5814.JPG` and, if present, a
   Lightroom merge of the same set. Report: dynamic range gained (stops of
   headroom above Base's clip), visible ghosts in static areas (should be none),
   seams/halos at tree/sky edges, per-stage timing at full resolution.
7. **Write the report** at `docs/design/hdr-merge-spike.md`: what worked, what
   did not, the numbers from steps 2–3 and 6, and a recommendation for WP4's
   engine: which of (alignment / deghosting / float DNG writing / preview speed)
   is the risk, and what you would change in hdr-merge.md §5.

**Hard rules.** Never fall back to an 8-bit or exposure-fused JPEG and call it
HDR. If the writer cannot produce a float DNG that another tool opens, the
report says so — that is a valid spike outcome.

**Accept.** The example runs end-to-end on three Sunrise sets; the DNG opens in
two tools (Storylight via the CPU half-size path, see Goal); the report exists and answers §7 above.

---

## WP4 — Merge screen (after JW reads the WP3 report)

**Go (JW, item 117, 2026-09-13: "sure, get started" / "yes go").** Before
the screen, the engine takes these changes from the WP3 report's comparison
with Lightroom (hdr-merge-spike.md §9) and from LightCraft v0.14
(`.research/lightcraft`, `crates/merge/src/hdr.rs`, `refine.rs`, `flow.rs`,
`docs/merge.md`; MIT OR Apache-2.0, port ideas, don't depend). Each is
measured on Juniper Picnic 91 set 2 against Lightroom's merge with the #577
harness (`crates/pipeline/examples/hdr_vs_lr.rs`) before and after, and on
the sets #585 adds:

- **E1. Edge-tolerant ghost test.** Compare after allowing a one-pixel shift
  (or on a small blur), open the mask (erode, then dilate) so a two-pixel
  outline is not motion, and never let "the Base wins" take a pixel the Base
  clips unless a second frame also shows motion there. Target: the cloud-rim
  blow-out and fringe (§9 item 5).
- **E2. Leave out pixels next to clipped photosites.** LightCraft's weight
  uses the max over the 3x3 neighbourhood (`1 - smoothstep(0.80·clip,
  0.96·clip, max within 1 px)`): a pixel next to clipped photosites reads low
  in the clipped channel, which gave them a magenta tinge round bright
  windows on real brackets. Likely part of our green-yellow fringe; measure
  E1 and E2 separately.
- **E3. Colour noise in the merged shadows**: a chroma-only smoothing, or the
  low-noise frames weighted in where the frames agree. Measure first; part of
  Lightroom's advantage is its lossy codec.
- **E3 status (measured 2026-09-13, hdr-merge-spike.md section 10): no engine change.** The
  merge's colour noise already equals the best input's; the gap to Lightroom is not a merge
  defect (Tech Lead: a merged raw is a master and denoise is an edit). "Left to Develop's
  colour NR" holds only once Develop can open the float DNG (today the GPU path reads a
  float raw as zeros, WP6), so the end-to-end check stays **open until WP6**: the merged DNG
  in Develop with colour NR at its default, exported, compared with Lightroom's export
  (JW, item 142: the export is the deliverable).
- **E4. Keep** the per-wing gain fit (matches Lightroom within 0.022 stop) and
  "the best exposed frame wins" where things move.
- **E5. Scale the output to the merge's ceiling** with `BaselineExposure`, as
  Lightroom and LightCraft both do, so a reader that clips at the white level
  still opens it at the Base's brightness. Format (WP6, measured): 16-bit
  half float with lossless compression (LightCraft: Deflate with the
  floating-point predictor) or lossless JPEG XL; never lossy for a master.
- **E6. Handheld alignment, measured first.** Our alignment is one shift of
  the whole frame, enough on a tripod. LightCraft fits features with RANSAC
  (translation, similarity or homography), refines at full size, then
  corrects small local shifts (parallax) and resamples once (Lanczos-3,
  clamped to the 4x4 neighbourhood's range). Run ours on the Estatoe Falls
  handheld set (#585) first; port their refinement only if the residual
  misalignment shows in the numbers. Keep merging on the Bayer plane (theirs
  merges after demosaic at ~4 GB for three 67 MP frames).

Build in this order, each step shippable behind the "Merge HDR..." entry:

**4a Shell.** "Merge HDR..." beside the badge in the open stack opens the
screen (hdr-merge.md §4.1): sources column left (mergeable raws only, labelled
by EV offset relative to Base, e.g. `−2 EV / 0 / +2 EV`), main image, sidebar
right, three tabs, no page scroll at 1600×900, 1280×720 and 900×1400. Use the
`.fit` container-query sizing from the prototype
(`%USERPROFILE%\Downloads\hdr_merge_layout_demo.html`; copy it into
`docs/design/prototypes/` in this WP so it is versioned). Hysteresis on the
left/top layout switch (±10% of the breakpoint). Before any merge: previews +
one **Merge HDR** button, nothing computed.

**4b Automatic. Built 2026-09-13 (Dev-3, #588), without Views and Save as separate steps: the
merge writes the file (Tech Lead's ruling); see docs/old/decisions-2026-10.md for the names and the
history/undo/redo design (D1), `app/src-tauri/src/commands/hdr.rs`, `ui/hdr.js`. Still to do from
this paragraph: the Problems overlay and the Compare view.**
Merge runs as a user-initiated task at **normal** priority
(not the chore pool; see @docs/design/task-system.md §7). Progress and cancel
go through the task system and messages (@docs/design/messaging.md); **no
waiting call on the window thread** (CONTRIBUTING §6b) — the command returns
a task id and the UI follows progress events. Result = **Baseline** (immutable
for the session). Views: Photo, Problems overlay, Compare (Baseline vs camera
JPG, labelled "Camera's HDR JPG (tone-mapped reference, not an input)"). Save →
full-res float DNG via the WP3 path, named as in WP3 step 5, written next to
the sources (decided here, with the auto-stack: SPEC H-7). **One history
entry** `hdr/merge`; undo per D1 asks "Are you sure? This can't be undone."
(with "Don't show this again", a Settings toggle under the gear, on by
default), then permanently deletes the file and removes rows and recipe; redo
re-runs from the recipe. Register the topic in `app/src-tauri/src/commands/`
alongside `photo.flag.set`; `history.rs` tests get: undo deletes the file and rows;
with the confirm on, cancelling it leaves file, rows and recipe untouched; and
undo-after-the-output-was-moved is a conflict (mirror
`undoing_a_dissolve_after_a_member_moved_is_a_conflict_not_a_ghost`).

**4c Eligibility.** Segmentation of the aligned, exposure-normalised stack
(one segmentation shared by all sources; superpixel-style, edges followed),
tiles grouped into **regions** by equal eligibility + diagnostics, target 5–20
regions on a typical frame. Persist the mosaic (tile ids, region tree,
algorithm version, alignment shifts, source identities) with the recipe; never
re-segment silently. Sidebar per region: id, area %, tile count, clean zoomed
crop with surroundings (no overlay), per-source reason strings, Include /
Exclude / Auto per source (semantics D3), read-only typical weights, "Use Base
only", **Refine** (D2: ≤5 children along tile boundaries; disabled with reason
when the region has 1 tile) and **Recombine** (siblings only). Selection tools:
click, marquee, select-by-condition. All edits via the mutation/undo path;
every edit re-renders the low-res Draft (<300 ms target at 1/4 res; state the
measured number). Guards: the last usable source in a region cannot be
Excluded; Include on an unusable source warns and does nothing there.

**4d Contribution.** Same mosaic; sidebar shows actual per-region typical
weights and bias sliders that **scale** the computed per-pixel weights
(never fixed percentages; clipped pixels stay at 0 for that source). Reset
region / reset all. Honour every Eligibility decision.

**Accept per step.** 4a: no page scroll at the three sizes; only mergeable raws
shown. 4b: merge → Save → the DNG appears in the stack and opens in Develop;
undo removes it; redo brings it back. 4c: on a Sunrise set with water, "Use
Base only" on the water region removes the ghost with no seam at the region
border (screenshot in the PR); Refine produces ≤5 children and does not change
the Draft; Include on a clipped source shows the warning and the Draft is
unchanged. 4d: biasing Dark raises its typical share where usable and leaves
clipped pixels at 0.

---

## Things the implementer must flag rather than decide

- WP1: rawler 0.8 does **not** decode the Lightroom DNG → stop and report; do
  not add a JPEG-XL path.
- WP2: the EXIF-at-fingerprint cost is over ~1 ms/file warm and the cache
  route is also slow → report the numbers before changing scan architecture.
- WP3: float DNG cannot be written in a form another tool opens → report.
- WP4: the task system cannot run a user task at normal priority with cancel
  without the planned refactor (@docs/design/mutations-refactor.md is marked
  "planned, not active") → say what the minimum is and ask.
- Anything that would widen scope (batch merge, brush/lasso, reference-frame
  selection, semantic zones) is out until JW says otherwise.

---

## WP6 — Develop path for a float DNG (#626; part 1 landed 1b86aed)

Gains, from the WP3 spike design: an R32Float mosaic upload and a float branch in
`demosaic.wgsl`, so the GPU Develop view opens a merged float DNG (WP3 only proves
the CPU half-size path). WP6 also decides the output format for real use:
half-float or Deflate instead of the spike's 180 MB uncompressed 32-bit float, if
an independent developer still reads it (hdr-wp3-spike-design.md §11 Q3).

**Part 1, done (1b86aed).** The GPU path did not need an R32Float texture: `finish_raw` uploads a
float raw's samples as half-float bit patterns in the same R16Uint mosaic (same 90 MB), and
`demosaic.wgsl` reads them back with `unpack2x16float`, selected by `black_range.z`. The GPU also
skips highlight reconstruction for a float mosaic (a merged file's values at its white level are
radiance, not clipped sensor values; the CPU path already did). Tests
(`tests/float_raw.rs`, red first): a float raw develops like the integer raw of the same scene
within 2 display levels at fit and at 1:1; values at the white level equal the half-scale picture
at +1 EV. So Develop already sees half-float precision whatever the file stores.

**Part 2, measured 2026-09-20 (`examples/hdr_format_probe.rs`, one real merge, `_T1A9034-SL-HDR.dng`,
8192 x 5464, 44.76 M samples, scaled to its ceiling: max 1.0, median 4.8e-3, min 4.1e-5).**

| Plane stored as | Size | vs f32 | Compress (all cores / one core) |
|---|---|---|---|
| f32, uncompressed (today) | 179.0 MB | 100% | none |
| f32, Deflate | 153.4 MB | 86% | 0.73 s / 5.2 s |
| f32, Deflate + floating-point predictor | 141.9 MB | 79% | 0.80 s / 6.2 s |
| f16, uncompressed | 89.5 MB | 50% | 0.01 s |
| f16, Deflate | 78.3 MB | 44% | 0.36 s / 2.6 s |
| f16, Deflate + floating-point predictor | **66.4 MB** | **37%** | 0.57 s / 3.9 s |

Half-float error against the f32 plane: relative error worst 4.9e-4, mean 1.8e-4 (11 bits; the
sensor's 14 bits near the top of the range are finer, a visible-never but real loss for a
"master"). In display codes: 0.22% of samples differ by one code at 0 EV, 0.63% at +4 EV, worst
1 code; deep shadows (below 2^-8 of the white level, 44% of the samples) 0.05% at 0 EV and 0.23%
at +4 EV, worst 1. Only 125 samples are below half float's normal range (2^-14); none of them
differs by a display code at +4 EV. Half float's subnormals therefore do not matter at this
merge's depth (about 14.6 stops under the ceiling); a deeper merge reaches them only where the
display is black anyway (2^-20 lifted +4 EV is under half a display code).
rawler 0.8 writes neither half float nor Deflate for floats, so the smaller files need a writer of
ours or a rawler patch (the planned fork, #533 phase 2); whether Lightroom and an independent
developer open such a file is untested until one exists.
