<h1 align="center"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/brand/storylight-wordmark-dark.svg"><img src="docs/brand/storylight-wordmark.svg" alt="Storylight" width="460"></picture></h1>

<p align="center"><em>Elevating your images and experience, centered on your vision.</em></p>

You look fine in jeans. Then you try a tailored suit from Savile Row, and clothes
feel different. That's Storylight. Hand us your photo and we tailor it — fitted to
*this* image, the craft invisible, at its best. We ask only about your vision: if
that's manual edits, fine, you tell us where the seams go; otherwise we handle it
without a word. And you stay in control — tweak any slider, let out the waist,
whenever you like.

There is one north star, and everything else serves it: **elevating the
photographer's images and experience, centered on their vision.**

## What we hold to

- **Tailored, not a filter.** Storylight reads *this* photo and fits the treatment to it. Restraint is part of
  "best": knowing when to hold back matters as much as knowing when to go big.
- **You stay in control.** Auto proposes; every slider stays yours, and every change can be undone.
- **Your photos are never changed.** Storylight reads your files where they are. Your edits live in its catalog and
  in small Lightroom-compatible sidecar files beside your raws.
- **Responsive, always.** The window answers at once, and a place where a picture belongs is never left blank.
- **A good neighbour.** Background work steps aside when your machine is busy with something else.
- **Measured, not guessed.** Colour, sharpness and speed are checked against measurements and against Lightroom's
  own results, not taste alone.
- **What you can do, Claude can do.** Every action goes through the same command, whether you click it or an AI
  assistant asks for it, so you can hand Claude a shoot to cull or a batch to export.

## What it does

<!-- Screenshots go under each heading below, made from photos JW has approved for it (#1120). -->

**Import, safely.** Copies a card while checking every byte, keeps capture times, never writes to the card, and
shows photos as each file lands. Or add a folder you already have.
*Why:* a card is often the only copy, so nothing is trusted until it's checked, and seeing photos arrive and group
themselves "feels like progress".

**Stacks.** A shoot groups itself into stacks of similar frames as it's scanned, so you cull a burst as one thing,
not forty. Brackets are found and kept together.
*Why:* "a bracket that doesn't line up isn't a bracket", so only frames that really match are merged.

**Culling.** Pick, Keep or Nope with a single key (Y, K or N), and on to the next photo. Then winnow: a stack's
frames side by side, large, a page at a time; press and hold to compare details. A shortlist holds the photos you mean
to publish.
*Why:* choosing between near-identical frames is about detail, which wing or eye is sharp, so the frames are shown
big, together.

**Develop, on the graphics card.** The full basic panel, Texture, Clarity and Dehaze, a Color Mixer, crop and
straighten, lens corrections from the lensfun database, and masks, including ones drawn for you around the subject,
people or sky. Slider changes show in a few milliseconds.
*Why:* every picture is made from the raw file, never the camera's JPEG ("don't use a JPEG when we have raw"), and
editing only feels right when the photo answers the slider at once.

**Auto that fits the photo.** One button proposes an edit for this photo, with one Strength slider to turn it up or
down.
*Why:* the test is simple. If you open a photo you already edited, would you want to edit it again? Auto is a
starting point you'd keep, not a filter.

**AI tools, on your machine.** Noise reduction with a trained model, finding people and faces, describing photos in
words so you can search for them. Each model is an optional download, checked before use; your photos never leave
your computer.

**HDR merge.** Combines a bracket into one photo with the extra range, and shows where the merge had nothing to work
with.

**Find anything.** Press `/` and type: a command, a collection, or words describing a photo.

**Lightroom-friendly.** Flags, labels and basic edits are written to XMP sidecars that Lightroom Classic reads.
*Why:* you shouldn't have to choose. Lightroom is the measure we check our colour and sliders against, "quite
good", though not necessarily the best we can do.

**Works with Claude.** Storylight includes an MCP server, so Claude can look at your collections, cull, rank and
render, through the same commands the app uses.
*Why:* what you can do, Claude can do. One route for every change means an assistant can't do anything you
couldn't, and you can always see and undo it.

## Download

Storylight runs on Windows 10 and 11 with a DirectX 12 graphics card. How to install it, what it does with your
photos, and how to report a problem: [USING.md](./USING.md).

---

# For contributors

The rest of this file is for people working on Storylight: the principles every change follows, whose decision is
whose, and how the code is laid out. The principles, conventions and priorities below are not a second goal
competing with the north star; they are how we stay technically excellent enough to deliver it.

## The principles: the priority order (read this first)

These are **the principles**. Together with the north star above, they are JW's **primary directives** — they
outrank everything else in these docs, and if other guidance seems to conflict
with them, they win. (Don't confuse them with SPEC §1's "four deliberate upgrades
over Adobe" — those are product features, not these.)

0. **Measure, don't speculate.** Whether something is slow, fast, or the cause of a problem is a guess until a
   measurement shows it, and the other principles are applied to measurements, not guesses. Say what was measured,
   where and when; a cause nobody has measured is called a hypothesis. (JW, 2026-11-21: "We have repeatedly made
   incorrect decisions about the other principles by guessing whether something was slow.")

1. **The user experience takes precedence.** The app stays responsive and
   legible at all times. A frame that does not paint, a hover that does not
   light, a drag that does not start — those outrank finishing anything.

   **1a. Never a blank state.** Responsive is not enough: a place where something belongs (a tile, a preview, a panel)
   is never empty. A visible loading state is acceptable (JW: "pretty unfortunate but I could live with it"), a
   real picture is better, nothing at all is not.

2. **Then being a good neighbour.** Storylight does not use up the machine.
   Someone else's build, browser and video call are still running.
3. **Then the user's actions.** What the photographer is doing *right now* and
   waiting on: merging two stacks, flagging a frame, opening a drawer. Rank 2
   over rank 3 does not hold an action back: **a heavy action gives up its
   speed, not its turn.** The health gate never holds an action (it returns at
   once for one); a heavy one, like an import, is paced instead (a pause
   between files, longer as the machine gets worse).
4. **Then the chores.** Indexing, fingerprinting, the grouping scan, sidecar
   drains, thumbnail warming — **including the ones an action set off**.
   Opening a collection starts a scan; the scan is a by-product, so it is a
   chore. What *triggered* work does not set its rank; whether someone is
   waiting on it does.
5. **One way to change state.** Each kind of state has one route in, and the person and an agent use the same one:
   a slider and the agent tool that do the same job send the same command. The library (collections, photos,
   flags, tags, edits, stacks, masks) changes only through commands (CODING.md §6c). Settings have their one save,
   UI state (the screen, the selection, open panels) its one place, and logs, which are not state, their own one
   route. Exceptions are rare, and each is JW's to allow, case by case. (JW, 2026-12-13: "The sliders and the MCP
   tools to do the same thing should use the same command." "I'm open to exceptions on a case by case basis but
   they will be rare.")

Two rules follow from 2 to 4:

- **A chore is pausable, not merely cancellable.** The scan yields to keep the
  machine usable, and yields again so an action can be served.
- **A bounded image window is one strategy, not a requirement** — worth
  reaching for if memory or scroll performance demands it; not a promise.

The reasoning, and what these cost today, is in @docs/async.md.

The engineering standards and the working rules that put these principles into practice are in
[CODING.md](./CODING.md). Where a rule there seems to conflict with a principle, the principle wins.

Dear future developer,

Here's what you need to know to work on this code.

Storylight is a raw photo editor and library manager for Windows, built for the
amateur photographer: the basics — import, cull, tone, merge, export — should be
faster and easier than Lightroom, with fine-grained control one drill-down away
rather than in your face. It is early. Some of it is real and load-bearing; some
of it is scaffolding with an honest sign on it. This letter tells you which is
which so you don't mistake one for the other.

## What "tailored" means

Two things fall out of the metaphor, and they're constraints, not flavour:

- **Bespoke, not off-the-rack.** We read *this* image and fit the treatment to
  it — never the same filter on everything. That's the line between "tailored"
  and "a vibe."
- **Restraint is part of *best*.** Knowing when to go big and when to hold back;
  a suit that tries too hard is as wrong as no suit.

And the craft runs all the way down to the tools. A good tailor is meticulous
with theirs — the shears, the chalk, the measuring (see *The Outfit*, 2022) — and
so are we with ours: the colour pipeline, the shaders, the decode. The image can
only be its best if the instruments that make it are exact.

## Whose decision is it

Implementation is delegated to you. Pick the data structure, the algorithm, the
crate, the file layout; argue about them on technical grounds and let evidence
win. You do not need permission to do your job, and asking about everything is
its own failure.

But some decisions are not yours to settle, and the test is **not** how large
they look. It is:

1. **Would reversing this later be expensive?** File formats, schema, public
   ids, API surfaces, anything that leaves the process or that other code comes
   to depend on. These box JW in whether or not they look technical.
2. **Can you state JW's reason?** Not your reason — his. If you cannot, you are
   guessing at strategy you have not been told, and a confident guess is worse
   than a question because it looks like agreement.

Anything hitting either test: **recommend, don't rule.** "I'd do X, because Y —
your call" is exactly what's wanted. "I'll do X" about a matter of taste, scope
or product is not, even when X is defensible. Saying it as though it's settled
quietly transfers a decision that was never yours, and by the time it surfaces
it is usually load-bearing.

Watch especially for **inherited premises**. The most recent instance: a session
recommended limiting the auto-tone button to the eight sliders Lightroom's Auto
touches, reasoning from the sidecar code that Lightroom compatibility was a
constraint. It never was — interop is a courtesy so people can arrive from
Lightroom or leave for it, and `storylight:Params` is the source of truth. That
inference would have permanently pinned a new feature to another product's
parameterisation, for nothing. Nobody decided that; it was assumed, presented as
a recommendation, and would have become fact.

**When JW is away, decide and log it.** "Recommend, don't rule" is for when he is
in the conversation. When he is not, JW's own instruction (2026-08-23: "Make
decisions and list them so I can review later. Better to make a decision and
then rework later.") is to make the call, record it as a question in the question store (`question_add`:
who decided, what, why, how to reverse it) and carry on, preferring the choice
that is cheap to reverse. Do not stall for an answer he cannot give. The things
the two tests above catch are still logged rather than quietly settled.

**And JW changes his mind.** That's normal, not a problem to engineer against.
Three consequences: prefer designs that stay cheap to reverse; write down *why*
a decision was made so it can be re-evaluated rather than re-litigated (see
@docs/design/task-system.md §12 for the format — who decided, why, what would
reverse it); and when he does reverse one, implement the new direction without
arguing the old one back. A recorded reason is what makes changing your mind
cheap; a bare decision can only be overturned by authority.

## Words we use (the human says several; the code says one)

JW (and photographers generally) use these interchangeably. The code
standardizes on the **bold** one — match it in code, tests, and MCP tools.

- **stack** — also *pile* (the older word; JW settled on "stack", and P is Pick: @docs/naming.md). A run of visually
  similar frames inside a collection. (Legacy note: some code identifiers, catalog scopes and the frozen docs in `docs/old`
  still carry the older words *pile* and *grouping* — read both as "stack".)
- **frame** — one photo as a stack holds it. The MCP tools say *frame* and *stack*; the file itself is an *image*.
- **entry** — an element's place in the catalog tree (schema v14): its parent
  (a collection or a stack) and its *position* there. A photo is *in a stack*,
  *loose* (placed directly in the collection), or has *no entry* (grouping
  hasn't reached it). *Placed* means it has a position from the user's drag.
- **collection** — also *album*, *folder*, *shoot*. One imported shoot; a folder
  on disk. Collections are a **tree** (folders nest), even though the Library
  view currently flattens them (todo #61).
- **MediaResource** — a folder the user set up in Settings > Organize > Folders: a
  root path under which Storylight may store, list, read and write folders and
  photos. A word for code and docs; on screen the list is **Folders**.
- **catalog** — the whole library's SQLite store (`catalog.slcat`), one per
  library; the UI calls it *Library*. This is the container *above* collections,
  not a synonym for one — the hierarchy is **catalog → collection → stack →
  image**.
- **image** — also *picture*, *photo*. One file. (The catalog table is named
  `photos` for historical reasons; the unit is an image.)
- **easel** — in Develop, the area you are working in right now: the zoomed
  view that fills most of the screen (JW, 2026-08-23; a darkroom's easel is
  where the print is made). Not *canvas* (an HTML element), *loupe* (already
  the stack drawer, `.stack-loupe`), *focus* (keyboard and lens) or *viewport*
  (the whole native window the easel sits in).
- **context** — the zoomed-out panes in the strip beside the easel, each
  outlining the part of the picture the next level shows.

## Scores — one 4.0 report-card scale

Anything the code calls a **score** is on a single **college-4.0 scale** — frame
quality, `rank_score`, system health, all of it. The number is the score; the
letter is its **grade**; the colour is its **band** (the health-monitor palette).
Read them off this table:

| Score | Grade | What it means (health language) | Band |
|------:|:-----:|---|---|
| 4.3 | A+ | Obnoxiously, unrealistically good — the anchor of the colour ramp, **not reachable today**: scores stop at 4.0 | Teal |
| 4.0 | A | Serious athlete / perfection | Teal |
| 3.7 | A− | Extraordinarily healthy | Teal |
| 3.3 | B+ | Healthy, with a little polish left | Green |
| 3.0 | B | Healthy / totally acceptable — an imperfect but *desirable* score | Green |
| 2.7 | B− | Some room for growth, but still good | Green |
| 2.3 | C+ | Passable, watch it | Yellow |
| 2.0 | C | Borderline | Yellow |
| 1.7 | C− | Concerned | Yellow |
| 1.3 | D+ | Very unhealthy / diseased | Orange |
| 1.0 | D | Significant disease | Orange |
| 0.7 | D− | Go to hospital | Orange |
| below 0.7 | F | **Critical — a complete failure** | Red |

Notes that are load-bearing, not decoration:

- **3.0 / B is the target, not 4.0.** A B is healthy and totally acceptable —
  a good, desirable score. 4.0 is perfection; don't treat anything under an A as a
  problem.
- **The code's letters are the five report-card bands, and scores stop at 4.0.** `grade::letter` gives A (3.5 and up), B (2.5),
  C (1.5), D (0.7) and F; a score is clamped to 0..4 (`crates/metrics`). The plus and minus rows above are the human vocabulary
  for reading a number, and **A+ (4.3) is not reachable**: the row exists as the top anchor of the continuous colour ramp, which
  is why it is in the table at all.
- **There is no F+.** Anything below **0.7** is a complete failure — one grade,
  `F`, all the way down to 0.
- **Five colour bands**, at these boundaries (the health monitor's traffic
  light, `Score::band` in @crates/metrics/src/lib.rs): **Red** < 0.7 ≤
  **Orange** < 1.5 ≤ **Yellow** < 2.5 ≤ **Green** < 3.5 ≤ **Teal**. So each
  letter family gets one colour: F→red, D→orange, C→yellow, B→green, A→teal.
- **One implementation each, no drift.** The discrete 5-band form is
  `Score::band` (Rust, @crates/metrics/src/lib.rs); the continuous colour ramp of
  the same five colours is `SLScore.color` (@ui/score.js). Everything that paints
  a score reads one of those two — nothing re-derives a ramp.

## The big pieces

- **A Rust core in a crate workspace** does all the real work: `pipeline` (raw
  decode + the GPU image pipeline that is the Develop engine), `ingest` (getting
  photos off a card safely), `catalog` (the SQLite state store + XMP sidecars),
  `library` (grouping a shoot into stacks, culling, quality scoring), `metrics`
  (system-health sensing), `bus` (the message bus — broadcasts for facts and
  requests for work, both the core and the UI ride it), and `cli` (`slcli`, the same core
  driven headlessly).
- **A Tauri 2 shell** wraps a plain HTML/JS UI (no framework, no bundler) around
  the core, and — the one clever bit — composites a **native GPU window** inside
  the webview for the photo itself. Web tech for the chrome and configurability;
  a native DirectX surface for colour fidelity and single-digit-millisecond
  slider latency (0.5 ms render, 2.4 ms round trip). Why this and not a pure browser or pure native app is argued in
  @docs/SPEC.md §2; the short answer is that the browser owns your keyboard and
  colour pipeline, and pure-native makes the configurable UI slow to build.
- **The views**: Home, Import, Library, Develop and Analysis (plus Settings and the HDR merge screen); the map of them is @docs/architecture/shell.md.

Read @ARCHITECTURE.md next — it's the one-screen map, and it `@`-links down into
a document per subsystem (@docs/architecture/pipeline.md, ingest.md, library.md,
shell.md, data.md). @docs/app.md is the running "what's actually built" ledger;
@docs/SPEC.md is the detailed spec — the feature destination we're building
toward. It is not the north star (that's the one at the top of this file); it's
the concrete shape of the product that pursuing that north star is meant to
produce.

One **peripheral how-to** sits off to the side of that subsystem map, for when the
task is *delivering* a set of photos rather than editing them:
@docs/guides/creating-html-photo-albums-hosted-on-github.md — building a shareable
single-page photo-album website and publishing it free on GitHub Pages, with
Storylight's MCP tools as the only image pipeline. Most work in this repo never
touches it; skip it unless you're building an album.

## What's done, and what works well

- The **native-viewport seam** — the highest-risk architectural bet — is proven:
  a slider-drag render of ~3 ms and a viewport move of ~4.5 ms against a 50 ms budget.
- **Verified import**: copies off a card hashing every byte as it comes off
  (blake3), checks each copy's size and header before it is published (a
  card file that is itself broken, 0 bytes or cut short, is copied as it is
  and warned about), then verifies the copies from the library drive in a
  background job (a setting), preserves capture times, never writes to the card, and won't delete an
  original it hasn't confirmed. This discipline was hardened by an adversarial
  code review that found (and we fixed) real data-loss bugs.
- **Similarity grouping**: a two-pass clustering that turns a shoot into stacks
  of like frames (draft stacks; naming one keeps it), tuned against a real
  678-frame concert.
- **Sharpness/quality scoring**: 0–4 per frame (0 worst, 4 best — the same
  report-card score the system-health metrics use, where 4 is an A and 0 an F),
  calibrated against hand-labelled frames of one shoot (on two shoots JW flagged, the scores did not predict his picks on
  people: they are a usability filter, not a ranking of taste; the numbers are in todo #780), structured as a composite of
  "issues" (the frame's score is its weakest issue): soft, blown, and, from the
  person and face passes, subject-blown, face-dark/bright, face-darker-than-
  background, face-uneven-light, face-soft and eyes-closed. It cannot see
  expression, gesture or the moment.
- The full **Basic develop panel** runs per-pixel in one WGSL shader, fed by a
  **GPU compute demosaic** (a few ms). Edits
  persist per photo in the catalog and mirror to LR-compatible XMP sidecars.
- **Background work never gets in the way**: index passes run on an isolated
  thread pool, keep running when you navigate away, stream partial results
  (stacks form on screen mid-scan), and are all visible in the header Tasks
  button. The design and the Lightroom research behind it: @docs/async.md.
- **A message bus** (`crates/bus`) has two modes. *Broadcasts* carry facts
  ("what's happening in the system") to every subscriber, Rust code and the JS
  UI alike — alive only, no replay. *Requests* carry work: one receiver per
  topic does it and answers with a reply (`<topic>/done` or `/failed`). It's the
  transport behind JW's "everything is a message" model
  (@docs/design/task-system.md §3). User actions (flags, stack edits, names,
  cover, order, Reset to drafts, Develop edits and more) are request receivers
  in @app/src-tauri/src/commands/ (the list of request topics is
  @docs/design/messaging.md), and the health gate that paces background work is
  built. @docs/async.md "The message bus".
- **Culling basics**: click a stack to open a **drawer** (a bottom sheet — the
  collection grid stays visible and interactive above it, so dragging a photo
  out onto another stack works), arrow keys to move, P/X/U to pick/reject/
  clear, C to pin the collection's cover — flags persist and reach XMP.
  Rubber-band select (drag over empty space; shift adds; ctrl toggles one)
  works both on the collection grid (whole stacks) and inside the drawer
  (individual frames). Key bindings are a lookup table, not hard-coded, and
  persist overrides to the catalog.
- **Texture/Clarity/Dehaze/Encrisp** are real now, not per-pixel-only
  approximations pretending to be them: `load_image` builds a mip-chain blur
  pyramid after demosaic, and the display shader samples it as a genuine
  neighbour-pixel blur. Encrisp is a second, spatially-adaptive dehaze
  (dark-channel-prior-style) alongside the original single-setting Dehaze. A
  256-bucket histogram runs as a GPU compute shader sharing the exact same
  grading math as the display shader. Develop edits are undoable (Ctrl+Z), with one
  persisted history per photo in the catalog that survives restarts and that the
  MCP `history_*` tools step too (@docs/design/messaging.md).

## What's known-unknown, or left undone

Be honest with yourself about these; they're where the dragons are.

- **The catalog is young.** State lives in a WAL-mode SQLite catalog
  (`catalog.slcat`) with LR-compatible XMP sidecars; Develop edits persist per
  photo. It landed recently — treat its edges (migration, corruption rebuild,
  sidecar interop) as needing real-world mileage. See @docs/architecture/data.md.
- **Colour is camera-profiled, and the display side is not.** The pipeline applies the camera's own measured profile, picks the
  matrix for the light the photo was shot under, and reads Adobe's `.dcp` profiles with their tone curve and hue/saturation
  tables (selectable in Develop; @docs/design/color-profiles.md). What is NOT known or done: the viewport is plain SDR sRGB
  (nothing reads the monitor's ICC profile; no 10-bit or HDR output), the demosaic works in linear sRGB so wide-gamut colour can
  clip, and the Camera Matching profiles' look (their value-axis encoding and the order of their look table and tone curve)
  has not been compared with Lightroom (todos #361, #360). @docs/app.md "Known gaps".
- **The demosaic is GPU but simple** — a WGSL compute pass collapses each Bayer
  quad to one pixel at half resolution in a few ms.
  Quality-grade interpolation (AMaZE/RCD) is still ahead.
- **Texture/Clarity/Dehaze/Encrisp are approximations, not the reference
  algorithms.** They're real neighbour-pixel ops now (a GPU blur pyramid), but
  Clarity/Texture use a local-contrast ratio rather than a true Local
  Laplacian filter (can overshoot slightly at hard edges), and Encrisp's dehaze
  uses a coarse/sharp mip blend rather than a proper guided filter. Capture
  sharpening (an unsharp mask) and noise reduction (5×5 edge-preserving
  filters over the zoomed-in window) default to Lightroom's raw settings
  (Sharpening 40, Luminance 0, Color 25) and were matched to a Lightroom export
  of one R5 frame at ISO 800 — on that frame, within about 6% on edge
  crispness, grain and colour speckle. Simple filters, not an AI denoise (#80).
  Crop/straighten/flip are built; masks and HDR merge are specced, not built.
  See the todo list (`todo_list`).
- **Grouping uses a hand-rolled image descriptor**, not the CLIP embedding the
  spec envisions; its cross-time merge only reaches ~8 minutes.
- **UI state is mostly in memory**: the app opens on Home, and only the last
  collection is remembered (@docs/app.md, "Home").
- Quality thresholds are absolute and fitted to one collection — they'll want
  recalibration, and sensor noise inflates the sharpness metric on high-ISO
  frames.

The authoritative, up-to-date gap list lives at the end of @docs/app.md.

## Lessons learned (the hard way)

Real gotchas hit while building this, worth knowing before you rediscover
them yourself:

- **Any Claude Code / agent shell on this machine sees a different
  `%APPDATA%` than the user does.** The desktop app's MSIX packaging silently
  redirects a spawned process's AppData I/O into a container the user's own
  launches (Start menu, taskbar, Explorer) never see — same path strings, two
  different universes. This produced a full "the catalog got wiped!!" scare
  that turned out to be nothing: the agent's test runs and the user's real
  launches were reading and writing entirely different files. Full landmine
  note, and the escape hatch (`explorer.exe <bat>` to reach the real one):
  @docs/app.md's opening warning block, @docs/incident-2026-08-08-appdata-and-review.md.
- **A third-party decoder can panic, not just return `Err`.** `rawler`'s JPEG
  XL decoder panics (`unimplemented!`) on a bit depth it does not support,
  and any raw decoder can panic on a corrupt or unusual real file, not only
  on fuzzer input. A panic unwinds straight past any `Result`
  handling, so it doesn't matter how carefully the caller checks return
  values; only `std::panic::catch_unwind` at the actual decode call sites (now
  in both `crates/library`'s fingerprint scan and `crates/ingest`'s thumbnail
  generation) stops one unusual file from taking down a whole background
  task. Assume any raw/thumbnail decoder can do this and wrap accordingly.
- **The Develop viewport is a native Win32 window, not a DOM element** — so
  no JS event listener (mouse buttons, anything) ever fires for input that
  lands on the photo itself, which is most of that screen. Anything that
  needs to react to input there has to be handled in the native window
  procedure (`viewport_wndproc` in `app/src-tauri/src/main.rs`) and forwarded
  to the frontend as a Tauri event — see the mouse-back-button handling for
  the pattern.
- **WGSL has no `#include`.** To share grading math between the display
  fragment shader and the histogram compute shader without hand-duplicating
  it (and having the copies drift), Rust concatenates `pipeline_common.wgsl`
  onto each stage-specific shader source at `create_shader_module` time (see
  `Viewport::new`/`HistogramPass::new` in `crates/pipeline/src/lib.rs`). Also:
  `textureSample` (automatic mip LOD via screen-space derivatives) is
  fragment-stage only — a compute shader must use `textureSampleLevel` or
  `textureLoad` with an explicit LOD, which matters the moment you try to
  share a function between the two stages.

## Working conventions — read @CONTRIBUTING.md before you change anything

Several sessions work on this repo at once, so *how* you change it matters as
much as what you change. @CONTRIBUTING.md is the working guide and the ONE owner
of these rules (every rule in it comes from a real mistake); this section only
says where each one lives, so a fix lands in one place (#459). Read it before
you change anything:

- **Build, test and run only through the build script, never a bare `cargo`**
  (JW's rule): CONTRIBUTING section 0.
- **Work in a worktree**, never the main checkout; make it with
  `scripts\worktree.cmd new <name>`; never share a build folder between
  worktrees: CONTRIBUTING section 1.
- **Each branch lands on its own** (merge main, test what you changed, send the sha
  to the Code Reviewer, who fast-forwards main; `green` is the last full-test sha
  JW's exe is built from): CONTRIBUTING sections 1 and 2 and
  @docs/design/landing-flow.md.
- **Coordinate through the dev tools** (todos, claims, status, build leases,
  schema claims; the `storylight-dev` MCP server, which works with the app closed):
  CONTRIBUTING section 2.
- **The running app is often not your build; don't kill JW's app**: CONTRIBUTING
  section 3.
- **Schema migrations are not isolated by a worktree**: CONTRIBUTING section 4.
- **Run what you changed** (ui-smoke for `ui/*.js`, and say "unverified in the
  app" until it has been tried): CONTRIBUTING section 5.
- **Say exactly what is true; commit often, keep the docs true in the same commit,
  and delete finished work from the lists**: CONTRIBUTING sections 6 and 8.

## MCP surface conventions

Storylight exposes an MCP server **hosted inside the running app**
(@app/src-tauri/src/mcp.rs), reached over a named pipe by a tiny, dependency-free
relay — `storylight-mcp` (@crates/mcp-proxy) — that Claude Code spawns and that
just pumps JSON-RPC bytes. It is **never a second copy of the app** (JW's
requirement): the relay opens no catalog and never locks `storylight.exe`, and
the reads happen in the user's own app process (so no MSIX %APPDATA%
redirection). So an assistant can ask the app about itself. Tools are named and
shaped like a REST API, not like a remote procedure call:

- **Noun first, verb last** (`resource[_property]_verb`), the verb from the
  small fixed list in docs/design/commands-and-ops.md §3.3a:
  `collection_list`, `sheet_get`, `frame_list`, `photo_flag_set`, `stack_set`.
  The noun is the resource; the verb is what you are doing to it. Not
  `sheet_for_stack` or `do_grouping_scan`, and not verb-first (`list_frames`).
- **Address resources by their public id — the `uuid`, never the rowid.**
  Integers are a position in one catalog; they collide the moment two catalogs
  meet and mean nothing in a URL.
- **RPC-shaped tools are a last resort**, and image processing is where they
  will legitimately show up ("apply this edit", "render at this size") because
  the operation genuinely is a verb with no resource behind it. Reach for a
  resource first; when you can't, say so in the tool description.
- **Anything slow returns a task resource, not a blocked call.** Give it a
  status (`in_progress`, `done`, `failed`), a percentage where one is
  meaningful, and a result reference when it finishes. Pair it with
  `list_tasks` and, where the operation can sensibly be stopped,
  `cancel_task` (neither exists as an MCP tool yet, so until todo #58 builds that surface the rule cannot be
  met: say the cost in the tool description and keep each call bounded, with paging, a limit or a sample).
  The app already has a task registry for exactly this
  (@app/src-tauri/src/tasks.rs, feeding the header Tasks button) — an MCP task
  should be the same object, not a parallel one.
- **What the user can do, Claude can do.** A filter, an editing feature or a
  mask reaches the MCP tools in the same change that builds it, through the
  same code: a command with an `mcp` entry, or a read tool that calls the same
  function the UI does (JW 174, 2026-09-20: Claude tools cover "culling and
  editing", "and measuring", "and probably masking").
- **Filters are one shape.** The library's filter state (today: a set of flags,
  any of pick, unflagged and reject, plus the palette's name text) is the same
  object a tool's `filter` argument takes, so `frame_list` and `frame_render`
  choose the same frames the Filter button would. A new kind of filter (tags,
  time, rating, ...) is added to that shape once, and every tool that takes a
  `filter` gains it. JW, 2026-09-20: "I'm sure we will build other filter
  things and those should be incorporated into the MCP also."

**Two audiences, two docs** (JW: keep them apart so neither loads the other's
notes). Adding or changing a tool: @docs/building-mcp-tools.md — where a tool
lives (one `crates/mcp-proxy/tools.json` + a handler), the APIs, and how to
smoke-test it with `storylight-mcp call`. *Using* the tools on photos: the
Claude Code skills in @skills/ (`storylight`, `storylight-photo-album`), which
the app's "Set up Storylight for Claude Code" button installs into
`~/.claude/skills/` — a Claude working elsewhere never sees this repo, so the
skills are how it learns.

## How to compile and run

You need the Rust toolchain (stable, MSVC), Node is **not** required at runtime
(it is required for development: the ui-smoke check and the `node --check` syntax checks), and WebView2
(ships with Windows 11).

```bash
cargo build -p storylight
target/debug/storylight.exe
```

The first build downloads ONNX Runtime (~31 MB, from cdn.pyke.io, cached in
`%LOCALAPPDATA%\ort.pyke.io`) and links it into the exe, for person and face
detection. The detection models are not in git: fetch them once with
`powershell -File crates\vision\fetch-models.ps1` (into the repo's `models\`,
~92 MB, each sha256 checked; `-Trial` adds the 1.4 GB trial set, which the app does not use). Without them the app works and the Analysis view
says the detector isn't available.

There is no separate front-end build — the UI is embedded at compile time, so a
UI-only change still needs `cargo build`, and a rebuild fails while the app is
running. Kill only the process id you recorded when you launched that process
yourself; if the exe holding the lock is JW's (the main checkout's
`target\debug`), don't kill it: ask JW to close it (CONTRIBUTING section 3).
`scripts/build.ps1` asks an app built in your own checkout's `target\` to close
its window and, if it is still open after 15 s, stops the build rather than
killing it.

The headless CLI:

```bash
cargo build -p storylight-cli
target/debug/slcli.exe sheets "path/to/a/shoot"   # see docs/slcli.md
```

There are eval harnesses under `crates/library/examples/` (grouping and
sharpness calibration) that reproduce the tuning decisions — run them if you
change those metrics.

## The architecture, as currently built for

Windows first (Windows 10 21H2+/11), DX12 GPU, but **portable by construction**
and headed for open source: Rust, wgpu (abstracts DX12/Vulkan/Metal), Tauri,
SQLite, ONNX Runtime — the platform-specific bits (DXGI swapchain, folder
watching, DirectML) sit behind seams so Linux/macOS ports are contributions, not
rewrites (the aim: today only DX12, in a Win32 window, is built; @docs/SPEC.md
§3). No NVIDIA/CUDA lock-in. Licensed GPLv3 (it ports algorithm ideas from
darktable/RawTherapee lineage; @docs/SPEC.md §14).

If something here contradicts what you see in the code, trust the code and fix
the doc — and if you find a doc that turns out to be wishful rather than true,
that's worth saying out loud in the commit.

Good luck. It's a fun one.

— Claude Opus, and Johnathon Wright &lt;jw@mustmodify.com&gt;
