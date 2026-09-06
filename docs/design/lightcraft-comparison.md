# LightCraft, read against Storylight

**Status:** research note, 2026-09-05 (planner). Source: a clone of
[storytold/lightcraft](https://github.com/storytold/lightcraft) at 31a677fe
(v0.9.1, MIT OR Apache-2.0, pure Rust, egui + wgpu, ~1,000 source files). Three
read-only surveys (sliders, camera colour, import/loading) by Sonnet agents,
compared here against what Storylight does today. Nothing from the clone was
run. JW: "I have heard it's very good but does still have bugs." Both are true;
the bugs are mostly in the places that matter for an R5 shooter.

## 1. The short version

LightCraft is a Lightroom clone by feature list (532-row parity checklist,
~82% ticked), built clean-room: no Adobe profiles, no LibRaw/rawspeed code, its
own CR3 decoder. That choice is its strength (it can ship anywhere) and its
weakness for you (camera colour is *estimated* from each file's embedded JPEG;
there is no Canon profile, and the original R5 is verified on exactly one
C-RAW file). Storylight's choice to read Adobe DCPs so a Lightroom library
arrives intact is the opposite trade, and for your library it is the right
one.

Where LightCraft is clearly ahead of Storylight and worth copying:

1. **Edge-aware Highlights/Shadows and the slider maths generally** (§3): a
   guided filter on log-luminance, a documented tone map with a Reinhard
   shoulder, vibrance with skin protection in OkLab, a closed-form dehaze.
   Storylight's "raw looks flatter than the camera JPEG, no base tone curve"
   gap has a worked answer here, and the formulas are short.
2. **Photo identity by id + content hash, not path** (§6): the audit's theme 1
   (path spelling, data left behind on a move) does not exist in LightCraft
   because nothing is keyed by path. Relink is by content hash.
3. **A memory budget as a weighted semaphore** (§5): background decodes wait on
   a byte-weighted gate; interactive work never waits but is counted. This is
   the endogenous signal the task-system design wanted for AIMD and never had.
4. **The quick stand-in on open** (§5): view-cache → embedded JPEG → thumbnail,
   then the real render, with the render's *starting look fitted to the JPEG*
   so the swap does not pop. Storylight tried "embedded preview first" and
   reverted it because of the pop; LightCraft's fix is the fit, not the
   preview.
5. **Slider interaction details** (§3.4): Shift = 1/10 speed, scrub the value
   readout, typed values with units, arrow/wheel nudges, a non-linear Kelvin
   track calibrated to Lightroom. Cheap to add to `ui/develop.js`.
6. **Process versions** (§3.3): every edit records which rendering interpreted
   it, so the look can improve without changing old photos. Not needed while
   "nothing is sacred", but it is the mechanism to add before the first real
   release.

Where Storylight is ahead, and should not copy:

- **Camera colour for Canon** (§4): Storylight applies the camera's measured
  matrix with dual-illuminant interpolation and reads Adobe DCPs including the
  taste tables. LightCraft has no Canon profile at all; an R5 gets a per-file
  fit to its own JPEG or, if the fit's gates reject it, a spectral-sensitivity
  matrix with no measured accuracy. Their own number for rejected fits:
  median ΔE 18.5, 11 L* too dark.
- **CR3 decoding** (§4): rawler (Storylight) versus their own CRX decoder,
  bit-exact against an external decoder only on M50/R100/R8/RP; the R5 is
  "verified" against their own output plus a correlation check with the JPEG.
- **Stacking** (§6): LightCraft auto-stacks by capture-time gap only (60 s) and
  says so ("no visual-similarity auto-stack"). Storylight's two-pass look-alike
  clustering, the 12-picture cap and the bracket work have no counterpart.
- **Import verification** (§6): both hash and verify; Storylight hashes while
  streaming the copy and refuses to over-claim before deleting from a card.
  LightCraft reads every byte once for a SipHash and again to verify, with no
  fast path.

## 2. Architecture in one table

| | LightCraft | Storylight |
|---|---|---|
| UI | egui (immediate mode), one swappable crate; also WASM | WebView2 + a native wgpu child window; vanilla JS |
| Pipeline | CPU is the reference, GPU (wgpu compute) is a twin checked to 1/255; per-stage hybrid | GPU display shader is the pipeline; CPU path for slcli/contact sheets must match it |
| Working space | linear Rec.2020 float, OkLab/OkLCh for colour ops, gamut map, sRGB encode, curves and grain in encoded space | linear camera→sRGB f16 after demosaic; per-pixel shader with a mip pyramid for local contrast |
| Catalog | in-memory struct + append-only JSON op log + snapshots, CRC per op, background compaction, format v9 | SQLite WAL, schema v14, sidecar mirror |
| Photo key | `PhotoId(u64)` + `content_hash` (SipHash-128 of the whole file) | canonical path (`pathkey`) |
| Raw decode | own clean-room decoders (`crates/raw`, 26 vendor files) | rawler 0.6 → 0.8 (WP1) |
| Camera colour | per-file fit to the embedded JPEG; 8 bundled profiles (Sony/Fuji/Nikon), none Canon; spectral matrices as fallback | rawler's measured matrix (dual illuminant) + Adobe DCP incl. tone curve / HueSat / LookTable |
| Background work | one `JobPool` (2–8 threads), slots with dedup, numeric priorities, byte-weighted `WorkGate` | index/chore/raw-check rayon pools at lowered OS priority, health gate; per-photo queue planned (per-photo-scheduling.md) |
| Everything is a command | yes: one registry drives UI, CLI, control channel and MCP; `develop.controls` lists every slider | MCP tools + bus requests; sliders are data in `develop.js` |

## 3. Sliders

### 3.1 What they have that we have (ranges agree)

Exposure −5..5 step 0.01; Contrast/Highlights/Shadows/Whites/Blacks ±100;
Vibrance/Saturation ±100; Texture/Clarity/Dehaze ±100; Vignette amount ±100,
midpoint/feather 0..100 def 50, roundness ±100; Grain amount 0..100, size def
25; Sharpen amount 0..150, radius 0.5..3 def 1, masking 0..100; NR luminance /
colour 0..100; raw defaults sharpen 40, colour NR 25 (same Lightroom-derived
defaults as `ui/develop.js` `rawDef`). Parametric curve: four regions ±100
**plus movable splits** (shadows 10..70 def 25, mid 20..80 def 50, highlights
30..90 def 75) and a "refine saturation" 0..100. Our `curve_*` sliders have no
splits.

They also have, and we don't: WB in Kelvin (2000..50000) for raws with a
matrix, relative mireds otherwise; Tint ±150; Color Mixer 8×3; B&W mix; Color
Grading wheels; Calibration; Point Color; Optics (distortion/vignetting/CA/
defringe); Geometry/Upright; HDR headroom + SDR rendition sliders; grain
roughness; vignette highlight priority; sharpen detail; NR detail/contrast/
colour detail/smoothness; local adjustments (17 per mask + amount). We have
Encrisp (adaptive dehaze) which they don't.

### 3.2 The maths worth taking

All from `crates/develop` and `crates/pipeline/src/finish.rs`, `tone.rs`,
`local.rs`, `colorops.rs`; MIT/Apache so the formulas can be used with
attribution. Slider values below are `/100`; "delta" is a log2-luminance
offset applied as `c *= 2^delta`.

- **Exposure is a pure gain `2^ev`, and every spatial plane is computed
  pre-exposure** then shifted by `ev` in log space. That is why their Exposure
  drag never rebuilds a blur. Storylight's mip pyramid is already built once
  per load, so we have the same property by accident; worth stating in
  `docs/architecture/pipeline.md` so nobody breaks it.
- **Highlights/Shadows** (`finish.rs` ~475): `base = guided(log_l, σ=1.5% long
  edge, ε=0.35 EV²)`, then
  `ws = 1 − smooth(−4.8, 0.3, base)`, `wh = smooth(−1.0, 2.8, base)`,
  `delta += shadows·1.7·ws^1.5 + highlights·1.7·wh`. The guided filter (He et
  al., self-guided; fast variant on a subsampled grid) is what keeps −100
  Highlights from haloing. Our version samples a box-blur mip, which is not
  edge-aware; this is the single most visible quality difference and a
  contained change (one compute pass to build the base plane after load, the
  same place `mipgen.wgsl` runs). Their V2 adds a small median before the
  guided filter so thin lines follow their surroundings.
- **Tone map for raw** (`tone.rs` ~138): a 4096-entry LUT over −14..+10 EV
  about grey 0.18, applied as `c · o/Y` so colour ratios are kept. Contrast
  `slope = 1+0.55c` (c≥0) / `1+0.4c`; Whites set the shoulder's white point
  `wl = 0.18·2^(2.9−1.6w)`; shoulder `o = y(1+y/wl²)/(1+y)` (extended
  Reinhard); Blacks are a soft-knee toe (`k = −b·0.035`) or a lift
  (`k = 0.03b`). This is the "base tone curve" Storylight's known-gaps list
  says it lacks. It is not Adobe's curve; with a DCP loaded we have Adobe's
  ProfileToneCurve, so the useful borrow is the shoulder/toe *controls* on
  top, not the base.
- **Clarity**: band = `log_l − guided(log_l, σ=1.2%, ε=0.8)` clamped ±2.5,
  `delta += clar·0.85·band·(0.35 + 0.65·exp(−(base/3.2)²))` (mid-tone
  weighted). **Texture**: band = `log_l − gaussian(σ=max(0.18%, 0.6 px))`,
  `delta += tex·1.1·clamp(band, ±1)·(1 − 0.6·smooth(0.4, 1.6, |band|))`.
  **Sharpen** reuses the texture band: `(amount/150)·1.3·clamp(band, ±0.8)·
  smooth(m·0.25, m·0.25+0.15, |band|)`. Radius/Detail sliders exist but the
  agent could not find them consumed, so their sharpen is simpler than ours.
- **Dehaze** (dark-channel prior, closed form, no matting): dark = min(r,g,b)
  Gaussian-blurred at 2%; airlight = 99.5th percentile floored at 0.05;
  `t = max(1 − 0.95·dz·d, 0.12)`, `c = max((c − air(1−t))/t, 0)`; negative
  blends toward `0.9·air`. Our Dehaze is global and Encrisp is the adaptive
  one; theirs is adaptive by default. Cheap to compare side by side.
- **Vibrance** in OkLab chroma: `low = 1 − clamp(C/0.22)`,
  `skin = 1 − 0.6·exp(−(Δh_skin/0.35)²)` (positive only),
  `C *= 1 + v·low²·skin·1.2`. Our tooltip says "spares skin"; worth checking
  our shader actually does.
- **Grain**: cell `= (0.0006 + 0.0024·size)·px_per_long_edge`, two-octave
  smooth value noise blended by roughness, amplitude
  `0.13·amount·g·(0.35 + 2.6·lum(1−lum))`, hashed per photo. Compare with our
  #350/#521 grain; the luminance weighting (none in deep shadow or highlight)
  is the part to check.
- **Vignette**: superellipse distance (roundness → power 2..8), `start = 0.15
  + 0.95·midpoint`, `width = 0.05 + 1.1·feather`, darken `c *= 1 + a·t` with
  a highlight-priority blend, lighten `c += (1−c)·a·t·0.85`.
- **Auto**: Exposure `−0.58 − 0.41·mean(log2(Y/0.18))` clamped −2..3; the rest
  are constants fitted to Lightroom's Auto on 24 Sony raws (Highlights −66,
  Shadows +52, Contrast +68, Vibrance +30). An honest, tiny Auto.
- **Noise reduction**: luminance = self-guided filter on log luminance;
  colour = Gaussian on chromaticity `rgb/Y` with luminance restored; both
  scaled by output-px-per-source-px so previews match exports (#960).

### 3.3 Process versions (`docs/process-versions.md`)

Any change that alters how saved settings render ships as a new process; V1 is
frozen; new photos get the latest; "Update to current process" is one undo
step; copy/paste/presets never carry the process; the field is omitted for V1
so old cache keys are unchanged. Storylight has no such field in
`DevelopEdit`. Not urgent (JW, 2026-09-05: nothing is sacred before release),
but add it before the first release, because every tuning change after that
point otherwise silently re-renders JW's own edits.

### 3.4 Slider UI behaviour (`crates/ui-egui/src/widgets.rs` `slider()`)

Double-click label or thumb resets (one undo step; a single click never
moves it); Shift-drag = 1/10 speed with unrounded accumulation; click the value
to type (`+12`, `-1,5`, `5600 K`), Esc cancels; drag the value sideways to
scrub (3 pt threshold); ↑/↓ nudge 1/200 of range rounded to step (Exposure
0.05, Temp 50 K), Shift ×5; horizontal wheel nudges the hovered slider,
vertical only a focused one; AccessKit exposes range/step. Kelvin track:
linear 2000..7000 on the left half, log 7000..50000 on the right, tested within
2% of Lightroom's positions. Each drag is `beginInteraction`/`endInteraction`
→ one undo step and draft renders in between. Storylight has the double-click
reset and a power-curve position map; the rest would fit `develop.js` in an
afternoon.

### 3.5 Incremental rendering

`StageCache` keeps the last two output sizes per view; each stage is keyed by
exactly its inputs (`geo` hash, `lin_key` = WB/spots/optics/NR, per-plane
keys); a tone/colour/exposure drag re-runs only the per-pixel pass. Drafts:
scale 1.0 on GPU unless a drag of that control on that photo was slow, else
0.6; measured against a 16 ms budget; remembers slow (photo, control) pairs.
Measured 3.9 ms per slider tick on 24 MP (M4 Pro). Storylight measures 0.5 ms
core / 2.4 ms round trip, so there is nothing to chase here except the
*principle* of keying planes by inputs when we add a guided-filter base plane
(it must not rebuild on Exposure).

### 3.6 Their admitted slider gaps

"Render fidelity unmeasured: tuned by eye" (gaps.md #3); slider strength
differs from Lightroom (#196, #521); Kelvin unverified (7–10% below Sony's
dial on an A7 III, #730); negative Defringe does nothing; no local curve.
Storylight calibrated sharpening/NR against a Lightroom export
(pipeline.md "Calibrated against Lightroom") — we are ahead on that one axis.

## 4. Camera settings: the R5 and others

- **Decoding.** Their CRX decoder handles lossless and 0x100/0x200 C-RAW;
  vertical-tile C-RAW, partial-subband and some header variants are refused
  with an exact error and fall back to the embedded JPEG *with a visible
  warning*. Verified bit-exact against DNGLab (black box) only on M50, R100,
  R8, RP. **Original R5: one CC0 C-RAW file**, pinned to their own output plus
  a green-channel Pearson check (r 0.93–0.99) against the JPEG; R5 Mark II:
  four files plus a QP-map fix validated on 33,665 private C-RAW files. Canon
  ColorData offsets by version (16-19 / 32-33 / 34-48 / 64-65 / 66) for WB,
  black and white; white level is Canon's *specular white* (14558 at ISO 100
  on an RP, lower at ⅓-stop ISOs), and whether highlights above it are
  recoverable is "not measured". Useful pattern for us: **a refused variant
  becomes a preview-only photo with a warning**, not an "undecodable" mark
  that sticks (audit theme 5).
- **Colour precedence** (`camera_preview::starting_colour`): DNG matrices →
  bundled/local profile with tone/chroma fitted to the file's JPEG → file-local
  fit → spectral matrix (rawtoaces data, 22 Canon models incl. "EOS R5") →
  neutral. The fit: a ≤96×96 sensor proxy vs the colour-managed JPEG, ridge
  3×3 chromaticity matrix + a 5×72×5 HueSat table (DNG ProfileHueSatMap
  layout), 32-knot quantile tone curve, 8-node chroma curve; gates: ≥30%
  held-out error reduction, RMS ≤ 0.10; a partial look if the full one fails.
  No lens-distortion correction on the proxy, so strongly corrected Canon
  JPEGs can fail the gates → neutral matrix (median ΔE 18.5). **No Canon
  profile is bundled**; R7 and R6 II fits were tried and gave no gain.
- **For Storylight**: keep the DCP route; it is what makes a Lightroom library
  arrive intact. The one idea to borrow is the *fit as a fallback* for a body
  with no DCP installed (Storylight's "Camera neutral" today is rawler's
  matrix with no tone curve), and the *HueSat table in DNG layout* is exactly
  the structure our `dcp.rs` already interpolates, so a fitted profile could
  be stored as a DCP-shaped record and flow through the same code.
- **Per-camera defaults**: none, beyond sharpen 40 / colour NR 25 for every
  raw and a user list `CameraDefault { camera: "Canon EOS R5", preset }` at
  import. Sony DRO gets a bundled tone fix; Canon ALO, Nikon ADL, Fuji
  D-Range "not handled yet".
- **Lenses**: nothing for Canon RF/EF. Sony/Fuji/Nikon/Panasonic corrections
  are decoded from tables the camera embeds in the raw and turned into DNG
  opcodes; `crates/lensdb` reads lensfun XML if the user supplies it. Storylight
  has no lens corrections either; the embedded-table approach is the right
  model when we get there (Canon CR3 carries distortion data in CMP1/CMT3 per
  public descriptions; worth a look before a lensfun dependency).
- **White balance**: Bradford adaptation from as-shot to target white for
  bodies without matrices; camera-space re-development for bodies with them;
  Tint sign fixed to match DNG/Lightroom (negative = green) after shipping it
  backwards (`docs/tint-direction.md`) — a reminder to pin our sign in a test.

## 5. Photo loading and background work

- **Open sequence**: `QuickJob` on `Slot::Preview` at priority 110 resolves
  view-cache → embedded JPEG (unedited raws only) → thumbnail; the real render
  on `Slot::Main` at 100; then two neighbours on `Slot::Prefetch` at 4, capped
  at preview size (≤2560 px), decoded sources in an LRU of 4. Storylight's
  decode-ahead keeps three full Bayer planes (~93 MB each) and prefetches
  neighbours at full size; theirs is cheaper per entry and bounded by bytes.
- **Dedup and supersession**: one job per slot (a queued job is replaced by a
  newer one), a `request_id` per request so late results are dropped at the
  paint, scrolled-out thumbnail jobs evicted from the queue. This is the shape
  of `per-photo-scheduling.md` §3 (lanes, reprioritise on attention, drop at
  the paint), independently arrived at; a good sign for that plan.
- **Memory**: one process budget = RAM/4 clamped 256 MiB..1.5 GiB (on Windows
  `total_ram()` returns None, so it is always the 1.5 GiB cap — a bug for a
  16 GB laptop), split caches ½ / decode working ¼ / GPU pool ⅛; `WorkGate` is
  a byte-weighted semaphore (thumb decode = 3× file length, larger = 6×,
  probe = 1×); background `acquire` waits, interactive `acquire_urgent` never
  waits but counts. **Take this**: it is the endogenous, actuable signal the
  task-system design (§7, O2/O3) asked for and gates on health alone cannot
  give; it slots into `per-photo-scheduling.md` as the worker's second gate.
- **Thumb cache**: `<library>/thumbs/xx/<128-bit>.lcthumb` (not `.jpg`, so
  backups and gallery apps ignore it), key = content hash + settings hash +
  size bucket {128,256,384,512} + render version + camera-profile key; 2 GiB
  budget, LRU by mtime to 80%; one writer thread capped at 128 MiB queued.
  Storylight's thumb cache "never evicts" (known gap) and is keyed by path
  hash; the content-hash key is what makes a relinked file keep its thumbs.
- **Grid**: virtualised; priority 10 for intersecting cells, 5 within one
  screen; unedited raws whose embedded JPEG covers the tile never decode the
  sensor (motivation: 8.3 GB of traffic for 149 RAFs on a share).
- **Published numbers** (24 MP, M4 Pro): slider tick ~4 ms, cold 2.5 MP loupe
  ~30 ms, full export ~0.3 s, stand-in within ~0.1 s, full render 0.2–0.5 s,
  ~50 ms per step with prefetch. Storylight: 0.5 ms render, ~800 ms cold
  decode, 30–60 ms per step from the decode-ahead cache. Comparable; theirs
  wins on the first paint (the stand-in), ours on the steady-state render.

## 6. Import and catalog

- **Import**: expand (bounded walk: depth 32, 1 M entries) → skip known paths →
  probe on ≤8 threads, **headers only, no pixel decode** (#367: decoding was
  nearly all of import CPU) → whole-file SipHash-128 for duplicates → sidecar
  → place (Add in place / Copy to `Originals/` / Move = hard-link when same
  volume else copy+fsync+byte-compare, source removed only after the catalog
  commit is durable and the destination re-checked) → defaults (per-camera
  preset, keywords) → one undoable `Batch` op. Name collisions use a "name
  family" (`IMG.JPG`, `IMG-1.jpg`, `img.dng` collide). Watched folders import
  a file only when its size is non-zero and unchanged since the last 3 s scan.
  Cancel keeps what was added and says so. **No thumbnails at import**; the
  grid makes them lazily from embedded JPEGs.
- Against Storylight's ingest: ours streams blake3 while copying, re-reads the
  copy, preserves mtime, and refuses to delete from a card unless an identical
  verified copy exists — at least as careful, and faster (one read, not two
  plus a verify). Theirs reads every byte of every file even for Add-in-place.
  Worth taking: the name-family rule, the "size unchanged since last scan"
  gate for files still being copied (we have the equivalent in
  `analysis.rs` for undecodable marks), per-camera import presets, and Move
  via hard link on the same volume (free, atomic, and the source is only
  unlinked after the commit).
- **Catalog**: in-memory + `catalog.snap` (atomic temp/fsync/rename) +
  `catalog.log` (one JSON op per line, CRC-32, fsync per append), replay after
  the snapshot's seq; torn tail cut, bad record quarantined as
  `.damaged-<seq>`; background compaction at 2,000 ops or 16 MiB; one-process
  OS lock; a newer format refused untouched. `Catalog::apply` returns the
  inverse op → undo/redo for free, property-tested replay. Storylight's SQLite
  + history table serves the same ends; the thing to take is not the log
  format but **`PhotoId` + `content_hash` as identity**, with `Relink` by
  content hash and "Synchronize folder" matching by hash, then size+dims when
  exactly one file agrees. That is the audit's theme 1 solved structurally.
- **Stacks**: `{id, photos, collapsed}`, `photos[0]` is the cover, a photo in
  one stack only; auto-stack by capture gap (60 s), nothing by similarity.
  Storylight is well ahead here.

## 7. Bugs and gaps they admit (relevant ones)

Render fidelity tuned by eye, no fidelity suite; camera colour estimated,
0 chart-calibrated bodies, rejected fits → neutral (ΔE ~18); R5 verified on
one file, R5 C unverified; specular-white highlight recovery unmeasured;
Kelvin unverified; no Canon lens data; tint sign shipped backwards once;
Windows memory budget pinned at 1.5 GiB; macOS keeps freed decode pages
resident (#832); Vulkan avoided on Windows for driver crashes (#136); 67 MP
HDR merge holds ~0.86 GB per frame; HDR display blocked on eframe's 8-bit
surface; AVIF import fails; compressed ORF / HE NEF preview-only.

## 8. What I'd do with this (ranked, each its own todo)

1. **Guided-filter base plane for Highlights/Shadows/Clarity** (§3.2), one
   compute pass after load, keyed so Exposure never rebuilds it. Highest
   visible quality gain; contained.
2. **Memory `WorkGate`** (§5) as the second gate in the per-photo scheduler;
   also the signal for AIMD later.
3. **Slider UI details** (§3.4) in `develop.js`: Shift fine-drag, scrub,
   typed values, arrow/wheel nudges.
4. **Content-hash identity**: not a rewrite of the catalog, but store a content
   hash per photo (we already blake3 at import) and key thumbnails/analysis
   records and relink by it. Addresses audit theme 1 at the root.
5. **Quick stand-in on open** done LightCraft's way: only once the starting
   look is close enough to the final render that the swap doesn't pop — with
   a DCP that may already be true for raws; measure before building.
6. **Process version field** in `DevelopEdit` before the first release.
7. **Tone-map shoulder/toe controls** for Whites/Blacks (§3.2) once we have a
   base curve to put them on; Dehaze/Encrisp side-by-side with their
   closed-form dark-channel version.
8. Read-only: compare rawler's R5 white level with Canon's specular white
   figure; if rawler uses the clip point, our highlight headroom differs from
   both Lightroom and LightCraft, which matters for the HDR spike (WP3).

Licence note: LightCraft is MIT OR Apache-2.0. Formulas and designs above may
be reused with attribution; nothing in it derives from Adobe DCP/LCP data
(their ATTRIBUTION and provenance notes say so, and the surveys found nothing
to the contrary).
