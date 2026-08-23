# Masking — the reference implementations, and what they imply for us

Status: **research + a recommended shape, nothing built.** Closes the "fully
open, no design" note on @TODO.md #73; the work items it produces are #146–#151,
and the geometry ones it leans on are #141–#145.

Up: @docs/SPEC.md §6 (Masking & Local Adjustments) and §7 (Crop / Geometry) ·
@docs/architecture/pipeline.md (the engine this has to fit inside).

JW asked for this specifically: *pull down the open-source editors, see how they
do auto masking, and make sure we are at least that efficient.* The answer is
below, and the short version is a genuinely good one for us — **the reference
implementations do their mask work on the CPU, and we do not have to.**

Attribution convention is @docs/design/task-system.md §12: who decided, why, what
would reverse it. Everything in §6 is a **recommendation**, not a ruling.

---

## 1. What was read

Shallow, blobless clones under `.research/` (gitignored — delete the directory
and nothing breaks):

| Repo | Why | What was read |
|---|---|---|
| `darktable-org/darktable` | the most complete open-source mask system there is | `src/develop/masks/*` (9 files, **26,626 lines**), `blend.c`, `src/common/ai/segmentation.*`, `densecrf.*`, `ras2vect.*` |
| `artpixls/ART` | the RawTherapee fork with the best *named, reusable* mask model | `rtengine/masks.{h,cc}`, `guidedfilter.*` |
| `Beep6581/RawTherapee` | the ancestor; local adjustments are newer and thinner | skimmed |

A number worth sitting with before planning: darktable's mask subsystem alone is
**26.6k lines — slightly larger than all of Storylight's Rust + JS put together
(26.8k).** This is not a feature; it is a subsystem, and it will not arrive in
one session. Sequence it (§7).

---

## 2. How darktable does masks

**Five hand-drawn shape types**, one file each, plus two that aren't shapes:

| Shape | File | Lines |
|---|---|---|
| brush | `brush.c` | 3,653 |
| path (bezier lasso) | `path.c` | 5,632 |
| ellipse | `ellipse.c` | 2,221 |
| circle | `circle.c` | 1,508 |
| gradient (linear) | `gradient.c` | 1,532 |
| group (the algebra) | `group.c` | 825 |
| object (AI segmentation) | `object.c` | 2,000 |

Note what is **not** on that list: there is no separate *radial gradient* — a
darktable ellipse carries its own feather, so it is Lightroom's radial mask.
Circle is the constrained case of ellipse. That collapses our shape count.

### Rasterize, then combine — on the CPU

Each shape rasterizes into a **CPU `float` buffer with its own bounding box**
(`px[i]`, `py[i]`, stride `r - l`). A group then folds them in list order with
per-item opacity `op`:

| Op | Math (`group.c` ~L378–436) |
|---|---|
| union | `max(a, b·op)` |
| intersection | `min(a, b·op)` |
| difference | `a · (1 − b·op)` |
| exclusion | `max((1−a)·b, a·(1−b))` |
| sum | `a + b` (clamped) |

Plus a per-shape `INVERSE` flag. That is the whole algebra, and it is the same
algebra Lightroom exposes as add/subtract/intersect.

**The efficiency finding.** Grep for OpenCL across those nine shape files and
you get **zero hits**. `blend.c` — the step that *applies* an already-finished
mask — has 135. So darktable rasterizes every shape and runs the entire group
algebra on the CPU, and only hands the finished mask to the GPU to blend.

That is not a criticism of darktable; it is a consequence of its pixelpipe,
where modules are CPU-first with optional OpenCL mirrors, and of masks needing to
survive on machines with no usable GPU. But it is exactly the constraint
**Storylight does not have**: our working image is already an `Rgba16Float`
texture on a DX12 device, the display shader already runs per-pixel every slider
tick at 0.5 ms, and we already ship a blur mip-pyramid and a histogram compute
pass. A mask, for us, is a single-channel texture written by a compute shader
next to the image it masks — no readback, no CPU buffer, no per-shape malloc.

So "at least as efficient as the reference" is not the bar to strain for. The bar
is *structurally lower cost than the reference*, and the way to fail it is to
port darktable's CPU buffers instead of its ideas.

### Parametric and detail masks — the cheap "auto" nobody talks about

Two darktable features do most of what users call "auto masking" with **no model
at all**:

- **Parametric masks** (`blend.c`): per-pixel ramps over a channel — luminance,
  `a`/`b`, R/G/B, hue, saturation, chroma — with soft in/out knees. This is
  SPEC M-6.1's "luminance range" and "colour range", and it is a handful of
  lines in a shader. It should be our *first* mask type, not our last: it needs
  no ONNX, no model download, no geometry cache, and it is the one that makes
  "make the sky bluer without touching the trees" work on day one.
- **Detail masks** (`detail.c`): a threshold over local signal change, computed
  **from the pre-demosaic sensor data on purpose** — the header is explicit that
  computing it from the module's ROI would miss regions because of scaling,
  rotation and earlier blurring. Positive threshold selects detailed areas,
  negative selects flat ones, `0.0` bypasses. One slider.

  For us the equivalent input is free: `load_image` already builds the mip
  pyramid, and level₀-minus-levelₙ *is* a local-detail signal. A detail mask is
  close to a no-op on top of what the pipeline already computes.

---

## 3. How darktable does *auto* (AI) masking

This is `src/common/ai/segmentation.h` + `masks/object.c`, and it is a **SAM
(Segment Anything) deployment on ONNX Runtime**, which is exactly the stack
@docs/SPEC.md §3 and @TODO.md #80 already commit us to (`ort` + DirectML). Six
design decisions in it are worth copying outright:

1. **Encoder and decoder are two separate `.onnx` files.** The expensive half is
   the *encoder*, which runs **once per image** and produces embeddings. The
   *decoder* runs per user click and is cheap. Everything else follows from that
   split — and it is why "AI masks" can feel instant despite a heavy model.

2. **Embeddings are cached, in memory and on disk** — and the disk cache key
   includes a **`distort_hash`: a hash of the geometry modules' parameters.**
   So moving an exposure slider does not invalidate the embedding; changing the
   **crop, rotation or perspective does.** This is a direct, hard dependency
   from masking onto our geometry work (#141–#145): whatever we build for crop
   and rotate must be able to produce a stable hash of its parameters, and the
   mask layer must key on it. Decide it once, at the start, not after both exist.

3. **The decoder is warmed on a background thread right after load**, because
   ORT compiles kernels lazily on the first `Run()` and that can take *seconds*.
   We have already learned this exact lesson in a different costume — #128, where
   the one-time DCP scan was moved off the interactive path and warmed at
   startup. Same shape, same fix, and it lands under principle 4: a chore.

4. **Point prompts carry labels**: `0` = background/exclude, `1` =
   foreground/include, `2`/`3` = box corners. So the whole UX is "click the
   thing; click again on what it wrongly grabbed". No lasso, no settings.

5. **Refinement is iterative** — the previous low-res mask is fed back as
   `mask_input` on the next call, so a second click *refines* rather than
   restarts.

6. **The result is refined, then vectorized**: `densecrf.cc` (243 lines) snaps
   the soft mask to real image edges, and `ras2vect.c` (293 lines) converts the
   raster mask into a **path** — so an AI mask becomes an ordinary editable
   shape the user can drag nodes on. That last one is the design insight of the
   whole file: *the AI is a way to author a normal mask, not a separate kind of
   mask.* It keeps the mask model small and it means every refinement control
   built for paths works on AI masks for free.

---

## 4. How ART does masks (the part darktable doesn't have)

ART's `rtengine/masks.h` is small and carries one idea darktable lacks and JW
asked for by name:

- **`LinkedMaskManager`** — `store_mask(toolname, name, …)` /
  `apply_mask(toolname, name, inverted, …)`. Masks are **named**, stored once by
  the tool that made them, and **referenced by name from other tools**, with an
  `inverted` flag at the point of use. That is SPEC M-6.5 ("masks are named and
  referenceable") and it is the mechanism behind JW's "merge multiple other
  masks to create a new mask": a mask whose *inputs are other masks by name*.
- **`ExternalMaskManager`** — load a mask from a file on disk.
- **`getDeltaEColor` / `MasksEditID {H, C, L}`** — colour-range masks expressed
  as ΔE from a picked colour, plus hue/chroma/luminance curves, feathered with
  `guidedfilter.cc`.

darktable's group is *positional* (a flat ordered list, op per item). ART's is
*referential* (name a mask, use it anywhere). **Referential is the superset**, it
is what SPEC M-6.2's "visible expression tree" wants, and it is what the AI chat
(SPEC A-10.2's `create_mask` / `adjust_mask`) needs in order to say "the subject
mask" and be understood.

---

## 5. Where our pipeline actually is (the constraints this has to fit)

Facts, checked against the code, not the docs:

- The Basic panel is **one WGSL fragment shader**, parameters arriving as
  **seven `vec4`s in a 112-byte uniform** (`Params` in
  @crates/pipeline/src/shaders/pipeline_common.wgsl). It is **full** — 24 live
  floats in 28 slots. Per-mask adjustment sets cannot go in it; masks need a
  **storage buffer**, not more uniform.
- The image is `Rgba16Float`, GPU-resident, **half-resolution and fit-view
  only**. There is no 1:1 path (#77) and no zoom or pan at all — which is why
  "pan" is a geometry work item (#145) and not a UI nicety.
- Orientation is applied **by swizzling UVs in the shader**, so rotation by
  quarter-turns is already free. Arbitrary-angle straighten and crop are *not*
  the same thing — they change the sampled rectangle and the output aspect, so
  they are a real resample, and SPEC G-7.4 wants them folded into **one** warp
  pass with lens correction rather than two.
- **The viewport is a native Win32 child HWND that ignores DOM z-index entirely
  and always paints above every HTML element** (@STYLE.md, and the reason DOM
  mouse events never fire over the photo). Crop handles, gradient pins, brush
  cursors and the red mask overlay all have to live **inside the wgpu layer**, or
  the native window has to get out of the way. @docs/SPEC.md §2 flagged this as
  the hardest engineering in the shell and said to budget real time for it — that
  is #141, and **every** item in both groups is behind it.
- Edits persist as a params blob in `develop_edits` + an LR-compatible XMP
  sidecar. A mask stack is much larger and much less LR-shaped than a slider
  set; where it lives is an open decision (§6).

---

## 6. Recommended shape (recommend, not rule — JW's call)

| # | Recommendation | Why | What would reverse it |
|---|---|---|---|
| 1 | **Masks are a GPU compute pass writing an `R8Unorm`/`R16Float` mask texture**, one per mask, composed on-GPU; nothing round-trips to the CPU | We are already GPU-resident; darktable's CPU buffers are a consequence of its pixelpipe, not of the problem | A mask type that genuinely can't be expressed in a shader (an iterative CPU segmentation) — and even then, cache its output as a texture |
| 2 | **Parametric (luminance/colour range) masks first, drawn shapes second, AI last** | Parametric needs no model, no download, no geometry cache, and is a few lines of shader; it delivers the most user-visible masking per line of code | JW wants a brush on screen before anything else, which is a legitimate product call |
| 3 | **Ellipse subsumes circle and radial; linear gradient is its own shape; brush is a stamped-path raster** | darktable's own decomposition after two decades; three shapes cover LR's four | — |
| 4 | **Referential, named masks (ART's model), not positional groups (darktable's)** | Superset of the positional model; it is what "merge masks into a new mask" and the AI chat's `create_mask("the subject mask")` both require | Naming proves to be ceremony users skip, and an ordered list with add/subtract per row is enough |
| 5 | **AI masks author an ordinary shape** (segment → CRF refine → raster-to-vector → editable path), rather than being a fourth kind of mask | darktable's best idea here; keeps the mask model small and makes every refinement control work on AI masks for free | Vectorization loses too much fidelity on hair/foliage, in which case keep a raster mask type and accept the extra branch |
| 6 | **The SAM embedding cache is keyed by a geometry-parameter hash from day one**, even before AI masks exist | Retrofitting the key after crop/rotate ship means re-deriving it from params that were not designed to hash stably | — (this one is cheap insurance; reversing it costs nothing) |
| 7 | **Mask stacks persist in the catalog as their own rows, and are *not* forced into the XMP sidecar** | Sidecar interop is a courtesy, not a constraint (@README.md "inherited premises" — this is exactly the trap that was called out about auto-tone); LR's mask XMP is large, private and version-fragile | JW decides round-tripping masks to Lightroom is a real requirement, not a nice-to-have |

**Licensing is already handled.** @docs/SPEC.md §14 commits Storylight to GPLv3
precisely so darktable/RawTherapee algorithm ports are legitimate. Porting ideas
and math from these three repos is in bounds; copying blocks of GPL source into
`crates/pipeline` is also in bounds under GPLv3, but should be *marked* where it
happens.

---

## 7. Sequencing

Geometry has to move first, because the overlay problem (#141) blocks both
groups and the geometry hash (#146/recommendation 6) is an input to masking:

```
#141 overlay/handles over the native viewport   ← blocks everything below
  ├── #142 crop + aspect        #143 rotate/straighten     #144 perspective
  ├── #145 zoom & pan (needs #77 full-res demosaic to be worth much)
  └── #146 mask substrate (mask texture + storage buffer + overlay viz)
        ├── #148 range masks (luminance/colour)  ← cheapest real masking
        ├── #147 manual masks (linear, radial/ellipse, brush)
        ├── #149 mask algebra + named/reusable/merged masks
        ├── #151 persistence (catalog rows; XMP is a separate decision)
        └── #150 AI masks (needs #80's ort/DirectML runtime)
```

Do not start #150. It sits behind the model runtime (#80), which is described in
@TODO.md as "the biggest bet here", and everything above it delivers without it.
