# Colour profiles — design and decisions

Status: correction layer **built** (`crates/pipeline/src/color.rs`); everything
else below is agreed but not written. Attribution follows
@docs/design/task-system.md §12 — who decided, why, what would reverse it.

## What a profile is

Two layers bolted together, and only one of them is opinion.

- **Correction** — the measured part. A matrix saying what real colour this
  camera's numbers mean, built by photographing known colours under known
  light. There is a right answer.
- **Taste** — the opinion on top. A tone curve and colour-shifting tables.
  Adobe's Landscape pushes greens and blues; Portrait softens skin. Same
  correction underneath.

## What was broken (fixed 2026-08-15)

There was no correction layer at all. The pipeline went demosaic → white
balance → grading → gamma, showing raw camera RGB as though it were already
sRGB. rawler ships a measured matrix for every camera it supports and we
ignored it. This was the single biggest reason a photo looked different here
than in another raw developer.

Three traps, all hit on the first attempt, all caught by adversarial review
before the change was believed. They are recorded in `color.rs`'s module docs
because each one will catch the next person:

1. `RawImage::xyz_to_cam` is vestigial in rawler 0.6.0 — declared, marked
   deprecated, never populated. `cam_to_xyz_normalized()` inverts a zero matrix
   and returns all NaN. A `!= 0.0` guard cannot catch that.
2. That same helper normalises to illuminant E, not D65, leaving a warm cast on
   every neutral. Compose the dcraw way instead: normalise in sRGB space.
3. `cargo check --tests` was failing, which is why 1 and 2 went unnoticed.
   `cargo check` alone is not enough before believing a pipeline change.

## Decision: read Adobe's profiles, taste included

**Who:** JW, 2026-08-15.

**Why — and this is the load-bearing reason, not "their Landscape is nice":**
your existing library arrives intact.

Lightroom saves *slider positions*, not finished pictures. Those positions were
chosen while looking at Adobe's rendering. Applied to a different starting
picture they give a different result, so every photo edited in Lightroom would
arrive looking wrong and need redoing. With Adobe's profile the same sliders
land on the same starting picture and it arrives roughly as it was left.

JW's own test for this: *"If I'm using the adobe profile and I open a file I
already edited will I want to re-edit it? If so, use Adobe."* The answer is yes,
so: Adobe.

**Scope this implies.** Reading only the correction half is worthless and must
not be shipped as though it were the feature. Measured across all 4,373 Adobe
profiles installed on JW's machine: **94.7% of cameras use the same
ColorMatrix across every one of their profiles**, and 86.9% of the
Landscape/Portrait profiles carry a placeholder ForwardMatrix. Importing
matrices alone would give a profile picker whose every option renders
identically — a feature that lies. The taste layer (ProfileToneCurve,
ProfileHueSatMap, ProfileLookTable) is where the difference lives, so it is in
scope or the job is not worth doing.

**Would reverse it:** if reading the taste tables turns out to be much harder
than the matrices (they are 3D tables with their own interpolation rules), the
fallback is not "ship matrices only" — it is "skip Adobe and build our own
looks instead".

**Limits to state in the UI, not bury:** matching is approximate. Our demosaic
and our sliders are not Adobe's internals; the profile removes the biggest
difference, not all of it. And this only matters for photos edited in
Lightroom — for new work here, Adobe's profiles are just another look.

## Known limitation: one illuminant

We take the D65 (daylight) matrix and ignore the Standard-A (tungsten) one that
rawler also ships. The DNG spec interpolates between the two by the scene's
white balance. Under stage or tungsten light we are using D65 well outside where
it was measured, so saturated colours drift — visible in the Oak Chorus frames.
Greys still neutralise, so it looks plausible rather than broken, which is
exactly why it needs writing down.

Worth doing before the Adobe work: Adobe's profiles ship the same two-illuminant
structure, so the interpolation serves both, and this one improves photos JW has
already taken rather than photos he might import.

## File format notes (measured, not assumed)

A DCP file is a TIFF container with a private magic number, one IFD, no image
data. rawler's own TIFF reader parses it as-is — no new dependency. An agent
read all 4,373 profiles on this machine in about 1.1 s, so this is not gated on
difficulty.

Tags that matter: ForwardMatrix1/2 (50964/50965), ColorMatrix1/2 (50721/50722)
as fallback, CalibrationIlluminant1/2 (50778/50779), ProfileName (50936),
UniqueCameraModel (50708) — plus, per the decision above, ProfileToneCurve and
the HueSatMap/LookTable family, which a matrices-only scope would have skipped.

Prefer ForwardMatrix over ColorMatrix where present (absent in only 14 of 4,373
files): it already carries the neutral-stays-neutral invariant without a
normalisation fudge.

## Still undecided

- **What our own taste layers should be**, and what to call them. JW wants it
  "named and accessible"; current internal names are "Camera neutral" and
  "Camera (no profile available)", which have not been reviewed for an amateur
  audience.
- **Where the choice is stored.** Investigation recommends the `develop_edits`
  params JSON blob (additive, no migration, reaches the XMP sidecar for free)
  over a column, which would require rebuilding the v6 `_edited` trigger.
- **What happens to edits made before this landed** — they were tuned against
  uncorrected colour and will shift. `params_version` exists, is written, is
  transported through XMP, and is currently read by nothing; bumping it lets old
  rows resolve to the passthrough profile and look unchanged.
