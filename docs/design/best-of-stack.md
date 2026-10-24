# Best-of-stack — automatic ranking + a picked winner

**Status:** Draft v0.1 (2026-08-16, autonomous overnight session) · **Owner:** JW
(challenge) · decisions here are this session's, flagged for JW's review.

## The ask (JW, verbatim intent)

> The app should pick a **first place** in each stack (show a **trophy icon** in
> the corner) and **shuffle the others by default in order of "best"** — until a
> user reorders it. "Best" is incredibly relative. Look at sharpness, whether the
> subject(s) are well framed, blur, color, eyes open if there are people. Balance
> all that.

## Why this is North-Star work

The North Star is *elevating the photographer's images and experience, centered
on their vision.* Surfacing the frame most likely to be the keeper — and ordering
a burst best-first — is elevation done invisibly: it saves the cull. Two
constraints fall straight out of the principles:

- **Progressive disclosure / not a black box.** The pick is a *suggestion*, always
  overridable. A user reorder wins and sticks; the trophy never locks a choice.
- **Tailored, not preset.** The ranking reads *this* burst (its own sharpness,
  exposure, faces), not a fixed filter.

## The core modeling decision — two different scores

The existing frame score is **min-of-issues** ("weakest link" — a frame is only
as good as its worst problem). That is the right shape for *acceptability* ("is
this frame usable?") but the **wrong** shape for *ranking* ("which of these five
usable frames is best?") — five frames that are all sharp and well-exposed would
tie at the ceiling and rank arbitrarily.

**Proposal (this session's, not a JW decision; built as v1):** keep the
min-issue score for the badge/acceptability, and add a separate
**`rank_score`** — a weighted *combination* of signals — used only for ordering
and picking the winner. They answer different questions and must not be
collapsed. Would reverse it: JW deciding one number should do both jobs (see
the badge question at the end). (Open for JW: whether the badge should stay
min-issue or also show the composite.)

## Signals

### v1 — computable now, no ML model (this session targets these)

Each signal returns a 0..1 sub-score (measured by `analysis::measure`, scored by
the rubrics in @crates/library/src/rubric/ (see `rank_parts_in` in
@crates/library/src/lib.rs): `SharpnessRamp` (or, with a judged face,
`rubric::face::FaceSharpnessRank` capped by `eyes_call`'s blink grade),
`rubric::tone` (exposure, contrast, colour), `rubric::blown::score_area` and
`subject_light_score` (both only ever lower the exposure term); the formulas and constants of the table below live there, not in the
measurement code). The analysis record stores the measurements (sharpness,
and the one tone measurement `stats`, `tone::ImageStats` from the 320 px
thumbnail, which the develop-state tags read too), not these sub-scores (JW,
2026-08-30), so they are judged on every read and retuning a rubric changes
every frame's rank at once, with no decode. (A record written before holds
512 px stats and the tone sub-scores until the first pass that wants stats
replaces both with the measurement.) `rank_score` is their weighted sum, then
scaled to 0.0–4.0 and clamped there (`rank_parts`). That is the README's
4.0 score scale, but only up to 4.0 / A — the table's 4.3 / A+ ceiling is never
reached by `rank_score`.

| Signal | How (CPU, from a downsampled decode / thumbnail) | Weight (initial guess) |
|---|---|---|
| **Sharpness** | existing variance-of-Laplacian metric (**known limits**, not validated: it reads low-texture scenes such as fog, cloud and sky as soft, #69, and a large blurred foreground drags a frame with a sharp face down; since then a judged face's own sharpness replaces it in the rank, and #539 covers the frames with none) | **0.60** |
| **Exposure** | luma histogram: penalize blown-highlight and crushed-shadow mass; penalize mean far from mid | **0.20** |
| **Contrast / tonal spread** | histogram spread (5th–95th percentile range); reward a healthy range, don't over-reward | **0.12** |
| **Colorfulness** | Hasler–Süsstrunk colorfulness; mild reward (punch), low weight so it can't dominate a technically better but muted frame | **0.08** |

*Honest status of the weights (#450, 2026-10-11): they were set from one frame's example against JW's rule, not fitted, and the 2026-08-23 run of `rank_stack` (#52) disagreed with JW's eye in 4 of 5 stacks; that disagreement is the open quality problem for ranking (see #69, #52, #231).*

**Tuned 2026-08-16 against a real burst** (206-frame *Roadside Flowers*, via the
`rank_dump` example). The first-pass 0.45/0.25/0.15/0.15 let a soft-but-colourful
frame (`_T1A8212`: sharpness 0.18, colour 1.0) rank ~2.39 — nearly tying genuinely
sharp frames (~2.6). JW's rule: *"if three sharp and one soft, the soft has to be
REALLY great to top — not just nicer colour."* So sharpness went to 0.60 and
colour to 0.08; the same soft frame now drops to ~1.9, well clear of the ~2.5
winner. Weights still sum to 1.0 (unit-tested), and live in one `const` block to
retune (later, per expert-spread #119, could be learned).

### Faces in the rank (built 2026-08-30, facerank session)

JW (2026-08-30): the rank of a frame with a judged face must reflect the
face's sharpness, whether the eyes are open, and blown pixels. Built with no
new weight (an AI proposal recorded in docs/old/decisions-2026-10.md, 2026-08-30
face rank; JW said weights aren't due yet):

- **Face sharpness replaces whole-frame sharpness** in the 0.60 sharpness
  slot when the frame has a judged face (`rubric::face::judged`: the largest
  face with confidence 0.75+, at least 4% of the frame's height) with its
  sharpness measured. Graded by `rubric::face::FaceSharpnessRank`, a log ramp
  from 0 at 5 (the plainly blurred faces) to 4 at 800 (the whole-frame ramp's
  top), wider than the acceptability rubric's 5-30 so faces that all pass
  still separate. A frame without a judged face ranks on the whole frame
  exactly as before.
- **Closed eyes cap that sub-score** at the eyes' grade
  (`rubric::face::EyesOpen`, 4 to a blink of 0.5, 0 from 0.7), the way blown
  caps exposure: a blink takes up to 2.4 points off the rank, so it sinks
  below its open-eyed neighbours, while a burst where every frame has the lids
  down is capped alike and still ordered by its other terms. No eye reading
  (no eye models, face under 64 px, mesh unsure) changes nothing. Lowered lids
  are weighed in the burst (JW, 2026-08-30: "use burst and head tilt"):
  lowered on 3 or more frames in a row of the stack, each within a second of
  the last, they are a held pose and cost nothing; a shorter run beside open
  eyes is a blink and is capped. A frame with no burst neighbours is capped
  unless the head is bowed 8 degrees or more (looking down)
  (docs/design/eye-state-trial.md, "Burst and head tilt").
- **Every face of a group counts** (JW, 2026-09-12, #174: "if there are four
  faces, any blink is bad. As we grow from that, we have to subtract less per
  blink because large crowds often have blinking"). The cap is on the group:
  n is the counting faces whose eyes could be read (`rubric::face::counting`:
  confident, at least 4% of the frame's height, and at least half the height of
  the tallest such face, so a crowd behind the group is not the group; an unread
  face is no evidence either way, the Code Reviewer's call on the plan's first
  point), b the ones whose `eyes_call` has a penalty (a held look or a look down
  stays free), w = min(1, 4b/n), and the sharpness sub-score is capped at
  `1 - w * (1 - the worst blink's grade)` (`GroupEyes::cap`). Up to four faces
  one blink on any face is the whole cap; with 8 read, one blink is half and
  two are the whole; with 20, one blink is a fifth. One face is as before.
  Sharpness and the face's light are still the largest face's. Each frame's
  burst (its largest face's lids) calls every face. On four collections
  (Gertrude, Asheville Oak Chorus, PRHS Prom, 1,374 frames in stacks) 17% of the
  frames carry a blink on some counting face, and the stack winner changed in 4
  of the 5 stacks examined, each time to a frame with no blink
  (`examples/group_blinks.rs`; sheets in `_pictures\group-blinks\`). Limits seen:
  a frame in which people look down (undetected faces) can win on having fewer
  faces to blink; 29% of the counting faces have no trusted eye reading.
- **Blown** is unchanged: the whole-frame and subject blown areas and the
  face's light still cap the exposure sub-score.

The person detector (RT-DETR) plays no part in any of this: everything above
works with YuNet alone (`subjects::ModelSet`).

### Deferred — not built

The Issue model is already a **composite**, so this slots in as a new issue/term
without reshaping anything (faces and eyes-open were built 2026-08-30, see
above):

- **Subject framing / composition.** Rule-of-thirds / headroom / subject
  centering needs subject or saliency detection. A weak proxy (where the
  high-detail region sits) is possible but noisy; deferring rather than shipping a
  misleading heuristic.

## Face model plan (two-tier) — JW's direction, 2026-08-16

JW: "yes face model. I want a **lightweight version** and then an **add-200MB-or-
2GB-or-whatever version** which we'll add to GitHub and can be downloaded by the
app separately (if that's reasonable / feasible)." It is feasible, and it's
already the shape SPEC anticipates:

- **SPEC N-7** plans for ONNX models "downloaded on first use (~200 MB)", and
  **SPEC §3 / §13** commit to ONNX Runtime + DirectML (any DX12 GPU, CPU
  fallback, no CUDA) with SAM 2 / MobileSAM as reuse. So a downloaded model tier
  is the intended design, not a new direction.
- **Distribution is feasible via GitHub Release assets:** up to **2 GB per file**,
  no Git-LFS needed, served over CDN. Repo files are capped at 100 MB, so the
  heavy model must be a *Release asset*, never a committed repo file. The light
  model (single-digit MB) can ship inside the app.

**Tier 1 — light, bundled, always available (whether the installer bundles it
is undecided, todo #175: how a release ships the models).** A tiny face detector + a cheap
eyes-open read, shipped in the installer so ranking works offline on first run:
- Detector candidates: **YuNet** (~0.3 MB ONNX, OpenCV's, fast on CPU) or
  **BlazeFace** (~1.5 MB). 
- Eyes-open: 5-point landmarks → **eye-aspect-ratio (EAR)**, or a small
  open/closed-eye classifier. Cheap, good enough to catch blinks.
- Runs on ONNX Runtime (CPU or DirectML). This is the first concrete use of #80.

**Tier 2 — heavy, downloaded on demand from GitHub Releases.** Better detection
in hard light, dense groups, profiles; proper landmark/attribute model (eyes-open
confidence, gaze, maybe expression). 100 MB – 2 GB.
- *Proposal (this session's, not built, not a JW decision):* downloaded on first
  use to `%LOCALAPPDATA%\Storylight\models\<name>-<ver>/`, **verified by sha256**
  against a manifest, cached; **falls back to Tier 1** when absent or offline. A
  models manifest (name, url, sha, bytes) ships with the app. **Risk:** a process
  launched with an MSIX package identity (e.g. from a Claude agent shell) has
  `%LOCALAPPDATA%` silently redirected into
  `%LOCALAPPDATA%\Packages\...\LocalCache`, so a multi-GB model could be
  downloaded twice or "missing" depending on who launched the app — see
  @docs/incident-2026-08-08-appdata-and-review.md. Would reverse the location:
  that risk proving real for users, not only for agent-launched dev builds.
- Surfaced as a one-time "Download the better face model (NNN MB)?" — progressive
  disclosure; never silent, never required.

**How faces enter the rank score.** As built (2026-08-30, "Faces in the rank"
above): the judged face's sharpness takes the sharpness slot and closed eyes
cap it, with the weights unchanged; the issues `face-soft` and `eyes-closed`
feed acceptability. The weighted conditional term this plan first sketched
was not needed.

**Shared with Auto / Fix it.** This is the same face detector
@docs/design/auto-and-fix-it.md needs (the `face`/`faces` tags, bounding boxes,
skin-aware sharpening). One shared design and one runtime seam (#80), not two
detectors.

## Winner + ordering behavior

- **Trophy** on `rank_score` #1 within a stack (corner badge, like the quality
  badge). Ties are broken by capture order (the order the frames are in: `winner::decide`, crates/library/src/winner.rs); a frame
  with no measurement sorts last, and a rejected frame is never the winner.
- **Default order** = `rank_score` desc, applied at display time in the drawer
  (and, if cheap, the stack's cover becomes the winner — a nice "the stack shows
  its best frame" touch).
- **User override wins.** Once the user reorders a stack (drag — ties to **#131**
  position/`stacks.position`), the auto-sort is suppressed for that stack (a
  `user_ordered` flag). v1 without #131 persistence: auto-sort only, and a manual
  reorder is a follow-up — documented, not silently missing.

## Automatic vs. on-demand

JW said "by default," i.e. automatic. Ideal end state: the ranking runs as a
**background chore** (tasks.rs `Spec`, throttled on machine health) when a collection is scanned,
cached like sharpness, so opening a stack is instant. v1 this session: compute in
the existing quality pass and cache; wire the drawer to use cached scores and
fall back to computing on open. Making it a first-class background pass is the
productionization step.

## Decisions & directions (2026-08-16 night — JW answered mid-build)

- **Score scale + colours (done, on master):** the 4.0 score table (0 to a 4.3
  A+ ceiling) is canonical in the README; `Score::band` gained a **teal** band and `score.js` is re-anchored to
  match (A→teal, B→green, C→yellow, D→orange, F→red).
- **Weights (done):** sharpness dominates — 0.60/0.20/0.12/0.08 (see above).
- **Faces (built 2026-08-30):** the detectors run on the ONNX runtime in
  `crates/vision` (YuNet; RT-DETR optional), and their models are fetched and
  sha256-checked by `fetch-models.ps1` (crates/vision/MODELS.md). The two-tier
  plan ("Face model plan") is the original direction; how a release ships the
  models is undecided (todo #175).
- **Auto-order (done):** drawer only; the collection grid keeps its own order
  (capture time, or the user's drag: #131/#140).
- **Cover = winner — yes; but the rest of the preview is NOT by rank.** A stack's
  top card becomes its trophy/winner frame. The **2nd and 3rd** preview cards
  should show the stack's **diversity** (most-different frames — e.g. by the
  existing signature / colour-grid distance), or, if that's hard, the **middle and
  final** frame. JW: the stack should preview what's *in* the stack, not three
  near-duplicates of the winner. **Built:** `stackSheets` puts the winner on top
  and fills the cards behind it with a time-spread sample (variety); true
  embedding-based diversity is a later refinement.
- **Rejects never win; hand scores (#710, JW 2026-10-04):** a rejected frame is never the winner (the trophy) and never
  a stack's automatic cover; the winner is the highest-ranked measured frame that is not rejected, and one function
  decides it for everything that picks one (`ui/library.js` `rankFrames`: the drawer's order and trophy, the stack card's
  cover, the cover under a flag filter; `crates/library/src/winner.rs`: `stack_rank_get`). If **every** frame of a stack
  is rejected there is no trophy, but the card still shows the stack's highest-ranked frame (rejects included): a card
  never shows nothing. Rejecting the winner moves the trophy and the cover at once; un-rejecting moves them back. A
  frame can also be **scored by hand**: a decimal 0 to 4.3 (keys 0 to 4, `/rescore 1.24`, `/rescore auto` to clear,
  `photo_score_set`), kept in the catalog (`score_edits`, schema v25, `Op::SetScore`, undoable), never overwritten by
  re-measuring, and **replacing both measured scores** of that photo (the quality badge and the rank), so it orders the
  stack and can win the trophy. The badge shows a hand score at any value, with a pencil ("Your score 1.24 (measured
  3.10)"). Pinning the collection's cover (C) is a different thing and is untouched.
- **Auto-reject trash (new):** a frame that is just trash — e.g. `_T1A8206`,
  sharpness sub-score 0.0, `soft` issue = F(0) — is **auto-rejected** (the
  X state), reversibly. Trash = the `soft` issue at **0 / F** (the "probably
  too soft to use" band), **never** the acceptability `score`: that is the
  lowest of *all* issues, so a sharp frame with a badly blown sky, a very dark
  face or a blink can also be F, and none of those is trash. Only frames the
  user hasn't already flagged; U/clear undoes it; surfaced, never silent.
  *Designed, not built* — it mutates flags + XMP, so it shouldn't run
  blind/untested; it hooks into the ranking-apply path via the bus (below),
  once per stack.
  **Open for JW:** even the `soft` F is unreliable until #69 is solved (fog,
  sky, shallow depth of field and shots through a crowd can grade F while
  looking fine). Hold the auto-reject until then, or limit it to frames soft
  relative to the rest of their stack? The trigger above is subject to that
  answer.

## Architecture: bus-triggered ranking (JW's direction)

Ranking rides the **message bus** (`crates/bus`), not a UI `invoke` on drawer-open
(the v1 stand-in). Intended flow:

1. **Any stack update publishes** an event (merge / split / name / flag / new
   cluster).
2. A **ranking subscriber** runs the stack's scoring (a chore throttled on machine health,
   `tasks.rs` `Spec`, `IndexCpu`), debounced/coalesced per stack.
3. When ranks are ready it **publishes "ranks ready for stack &lt;id&gt;"**.
4. The **UI subscribes**: if it's showing that stack (drawer open) or a collection
   containing it, it repaints trophy / order / auto-reject; otherwise nothing. No
   polling, no invoke-on-open.

This is the "everything is a message" model (@docs/design/task-system.md §3) and
folds the cover=winner refresh into the same "ranks ready" message.

**Built (v1):** `library_quality` publishes `quality/ranked {collection}` when a
collection's scores are ready; `ui/library.js` subscribes and, if it's the open
collection, repaints the winner covers (in place, no reflow), re-orders + re-
trophies the open drawer, so the trophy/order appear even when the drawer opened
mid-scan (the "no trophy on a big collection" bug). The trigger is `ensureQuality`
on collection-open plus that completion message. **Remaining:** a *backend*
subscriber that re-ranks on stack-update events (today the UI re-renders covers
from cached scores after an edit, which is enough since frame scores don't change
on merge/split), and **auto-reject trash** folded into the same message.

## Remaining open questions

- **Badge.** Keep the min-issue "acceptability" badge as-is, also show the
  composite `rank_score`, or fold them into one number? (Left as-is for v1.)
- **Auto-reject trigger.** Hold the (unbuilt) auto-reject until #69 is solved,
  or limit it to frames soft relative to the rest of their stack? Either way it
  must not look at the acceptability score (see "Auto-reject trash" above).
