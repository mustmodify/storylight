# Colour profiles — design and decisions

Status: **built and verified on GPU and CPU**, selectable in Develop; the
choice is remembered per photo (#124, built).
Attribution follows @docs/design/task-system.md §12 — who decided, why, what
would reverse it.

Done: the camera's own measured profile (`color.rs`), dual-illuminant
selection, Adobe `.dcp` reading including the taste layer (`dcp.rs`), and the
whole chain in the demosaic shader. `open_image` takes a profile name and
returns the one used plus the ones available.

The picker is built too (`renderProfilePicker` / `setProfile` in
`ui/develop.js`; #123). The choice is remembered too (#124): `DevelopEdit.profile` lives in the
`develop_edits` params blob, so it persists and reaches the XMP sidecar, and it
is read before the file is decoded. `ui/develop.js` keeps it outside Reset and
undo on purpose (changing a profile re-decodes the file, and it says which
picture you are looking at, not how it is edited).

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

Three traps were hit on the first attempt; see "What the build actually taught
us" below. They are also recorded in `color.rs`'s module docs.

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

**Scope this implies** *(Claude's technical reasoning from the measurement
below, 2026-08-15 — not a separate JW ruling).* Reading only the correction half is worthless and must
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

Two more limits: **"Adobe Color" is not a DCP** (#125) — Lightroom's default
since 2018 is an XMP Look, so we cannot read it; harmless for JW (his sidecars
all name "Adobe Standard") but a newer Lightroom user's default will be
missing. And **untested beyond one GPU** (#126; see "Portability").

## Dual illuminant — done (matrix); DCP blending landed 2026-08-29

The 2026-09 work covered the camera matrix only. A DCP's own two calibrations
were blended for the shot's light later, on 2026-08-29 (see "Default look").

A camera is characterised twice, under tungsten and under daylight, and the
right matrix lies between them. We now solve for the scene the way the DNG spec
does: guess daylight, work out the neutral, re-pick, iterate (converges in two
or three passes, capped at four). Interpolation is linear in **mireds**, not
kelvin — 2000K to 3000K is a far larger visual step than 6000K to 7000K.

Measured: JW's Craggy sunrise lands near daylight, the Oak Chorus frames pull
hard toward tungsten.

## File format notes (measured, not assumed)

A DCP file is a TIFF container with a private magic number, one IFD, no image
data. rawler's own TIFF reader parses it as-is — no new dependency. An agent
read all 4,373 profiles on this machine in about 1.1 s, so this is not held back by
difficulty.

Tags that matter: ForwardMatrix1/2 (50964/50965), ColorMatrix1/2 (50721/50722)
as fallback, CalibrationIlluminant1/2 (50778/50779), ProfileName (50936),
UniqueCameraModel (50708) — plus, per the decision above, ProfileToneCurve and
the HueSatMap/LookTable family, which a matrices-only scope would have skipped.

Prefer ForwardMatrix over ColorMatrix where present (absent in only 14 of 4,373
files): it already carries the neutral-stays-neutral invariant without a
normalisation fudge.

## What the build actually taught us

**Adobe's matrices alone render worse than no Adobe at all.** Not marginally —
flat and desaturated, close to uncorrected. Their forward matrix is deliberately
conservative and the hue/sat table carries the saturation: on the R5's Adobe
Standard the saturation scales run 1.000 to 1.634 and never below 1.

So "ship the matrices, add taste later" — the obvious staging, and the one this
document originally implied — would have made every photo worse en route. In
this area a partial implementation is not a smaller version of the finished one.
`ColorProfile` now carries its `Look` inline so that a matrix-only render of a
DCP profile is not expressible.

**Three things were confidently wrong before adversarial review**, all of which
would have shipped looking plausible:

1. `RawImage::xyz_to_cam` is vestigial in rawler 0.8.0 — never populated, so
   `cam_to_xyz_normalized()` returns all-NaN for every camera, and a `!= 0.0`
   guard cannot catch NaN. Every pixel of every photo would have rendered as
   garbage.
2. That helper also normalises to illuminant E rather than D65, leaving a warm
   cast on every neutral. Compose the dcraw way instead: normalise in sRGB
   space.
3. `cargo check --tests` was failing, which is precisely why 1 and 2 went
   unnoticed. `cargo check` alone is not enough before believing a pipeline
   change.

And two in the DCP work: a chromatic adaptation Adobe does not perform on the
forward-matrix route, and a proposed invariant (`satScale == 1` at zero
saturation) that is false in 28% of real profiles. The true invariant is
`valScale == 1`; neutrality survives because `s * satScale` is zero when `s` is,
not because `satScale` is one.

## Verification

`gpu_matches_cpu_through_every_adobe_profile` runs a real raw through an installed
Adobe profile on both paths and compares every pixel: worst channel difference
0.0019, which is f16 storage rounding on the working texture, not disagreement.
That test earns its keep — the shader reimplements an HSV round trip, trilinear
interpolation over a 3D grid and a binary search along a tone curve, and each is
somewhere the two paths could quietly diverge.

The tables reach the GPU as a **read-only storage buffer indexed by hand**, not
as 3D textures sampled by hardware. Hardware linear filtering carries only a few
fractional bits and the weights vary by vendor, so a sampler would approximate
what the CPU computes exactly — and the parity test would have had to be
loosened until it stopped catching real bugs. Nothing used here is an optional
GPU feature.

Two `--example` binaries exist for looking rather than asserting: `color_ab`
(uncorrected vs the camera profile) and `dcp_ab` (ours vs Adobe's), both writing
a side-by-side JPEG.

## Portability

Designed for it, tested on one GPU — an RTX 2060 via DX12. wgpu covers Vulkan
and Metal too and the parity test would catch a vendor difference immediately,
but nobody has run it on AMD, Intel or a Mac. The CPU path does identical maths,
so `slcli` renders correctly with no usable GPU at all. (#126.) Cameras are
covered: Canon R5 (CR3) and 5D Mark III (CR2) both pass, including GPU/CPU
parity.

## Default look (2026-08-29)

JW found Develop "dull and darker" than Lightroom; the full entry is the
2026-08-29 default-render entry in @docs/old/decisions-2026-10.md.

- **Adobe Standard is the default profile** when it is installed
  (`color::DEFAULT_PROFILE`). A photo where "Camera neutral" was picked by name
  keeps the camera matrix.
- **A fitted base tone curve** ends the display (`display_encode`,
  @crates/pipeline/src/base_tone.rs), fitted to a Lightroom export. A profile
  with no curve of its own, Adobe Standard and "Camera neutral" among them,
  gets it; one that carries its own curve does not (`gets_base_look` in
  @crates/pipeline/src/lib.rs).
- **The default profile never waits for the profile index**:
  `dcp::adobe_standard_direct` reads the camera's Adobe Standard straight from
  where Adobe installs it.
- **A DCP's two calibrations are blended for the shot's light**
  (`ColorProfile::from_dcp_for_light` in @crates/pipeline/src/color.rs):
  matrices and hue/saturation maps, linear in mireds.

## Still undecided

- **What our own taste layers should be**, and what to call them. JW wants it
  "named and accessible"; current internal names are "Camera neutral" and
  "Camera (no profile available)", which have not been reviewed for an amateur
  audience.
- ~~Where the choice is stored~~ — **built (#124)** in the `develop_edits`
  params JSON blob (additive, no migration, reaches the XMP sidecar for free).
- ~~What happens to edits made before this landed~~ — **settled 2026-08-15
  (JW): "I do not care about storylight edits."** There were five. No migration,
  no `params_version` work; they shift and that is fine.
