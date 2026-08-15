# Auto and Fix it — design notes

Status: **agreed shape, not yet built.** Conversation 2026-08-09 (JW + Claude).
Nothing here is implemented. Decisions are attributed per
@docs/design/task-system.md §12 — who decided, why, what would reverse it.

## The two buttons

Both live in the stack drawer.

| | Auto | Fix it |
|---|---|---|
| Output | slider values | a corrected picture |
| Visible in the panel | yes | partly — via the sliders it recovers |
| Undoable | yes | yes |
| Writes to sliders | yes | **as much as it can** (see below) |
| Buildable today | yes | no — needs the model runtime (#80) |

**Who/why (JW, 2026-08-09):** two buttons rather than one, because the two
bodies of work behind them genuinely differ (see "Background").

Fix it started as "doesn't touch sliders, for now". JW revised that in the same
conversation once the costs were laid out: *"ok well fine, then we do what we
can to reverse-engineer."* So **Fix it applies its result, then works backwards
into slider values and moves the sliders to match.** Whatever the sliders cannot
express stays behind as a residual layer.

**Order:** Fix it runs on top of the sliders. Sliders first, then Fix it.
*(JW: "I don't think it matters. Either you played with the sliders, then said
'whatever fix it', then you play some more, or you just say 'fix it' and you
play.")* Would reverse it: evidence that the two visibly fight in practice.

## Background: why two, not one

Two kinds of published work, and they produce different things.

**Settings-out.** The tool returns numbers — "exposure +0.4, shadows +12" —
and our pipeline applies them. Smaller, older body of work (Exposure, TOG 2018;
Harmonizer; RSFNet). This is what **Auto** is.

**Pixels-out.** The tool returns a finished picture. There are no settings
inside it to return: it is not "exposure +0.4", it is millions of small
per-pixel decisions. Nearly everything published since ~2020 is this kind,
because the training signal is direct and it doesn't require caring what
sliders any app has. This is what **Fix it** is.

Pixels-out tools also do *implicitly local* work — lifting a face while holding
the sky — without ever creating or naming a mask. That matters below.

## Recovering settings from a picture (the bridge)

You cannot read settings out of a pixels-out result, but you can **derive**
them: compare before and after, build the map of input brightness → output
brightness, and fit slider values to that curve. Fitting against a few hundred
curve points is far cheaper than fitting against whole images, and our renderer
is fast enough to do it across the whole library.

Two uses:

1. **Manufacture training data for Auto.** The expert dataset is 5,000 photos;
   a pixels-out teacher can label as many as we like, including JW's own
   library — which already matches his camera, lens and actual scenes.
2. **Find where masks are needed.** The map comes out as a clean line when the
   edit was global and fuzzy when it was local. That fuzziness is a measurement
   of what global sliders cannot express — a candidate mask, derived rather
   than guessed. Feeds #73.

**Caveat:** this scales a standard, it does not choose one. The student
inherits the teacher's taste including its bad habits, and the numbers can't
tell you whether the teacher was any good.

## What the residual layer costs

Reverse-engineering removes most of the problems with Fix it being invisible:
the sliders now move, so they no longer contradict the picture, they respond
normally when dragged, and the saved edit describes most of what you see.

What's left is the part global sliders can't say — the implicitly-local work
(face lifted, sky held). That remainder still needs to be **its own stored
layer with a model version stamp**, and still needs to be visible in the UI as
a thing that is on, because:

- It drifts: same photo, newer model, different residual.
- Stacks can flicker: run per frame across 30 near-identical shots and the
  residuals won't match each other. Per-stack Fix it avoids this.
- A sidecar read elsewhere gets the slider part but not the residual.

The consolation is that the residual is now *small and meaningful* rather than
the whole edit — and it is exactly the mask signal described above.

## Training data

**MIT-Adobe FiveK** ships a Lightroom catalog containing individual slider
values and full adjustment history for 5,000 photos × 5 expert retouchers.

**Do not train on their slider values.** Train on the expert *outputs* and
solve for whatever **our** slider values best reproduce them.

**Why (this session's technical reasoning, not JW's decision):** training on
Adobe's numbers would import Adobe's parameterisation permanently — Auto could
only ever express what their sliders express, our tone curve would be pinned to
matching theirs, and any slider they lack (`encrisp`) would be outside Auto's
reach forever. Lightroom compatibility is a courtesy for people arriving or
leaving, not a constraint (`storylight:Params` is the source of truth), so
there is nothing bought in exchange. Would reverse it: if fitting our sliders
to expert outputs turns out to be too slow or too ill-conditioned to be
practical.

Training must be **semantics-aware** *(JW)* — conditioned on the tags below,
not one global model.

## Expert spread in the UI

*(JW, 2026-08-09)* Under each slider, show where the five experts would have
put it — a line/range across the bar, labelled "recommended" (to the side if
the bar is too small). **Expert C is the default** *(JW)*, matching the
convention in the literature.

This is also the answer to the standing "how aggressively should Auto push"
question: it stops being a constant we guess and becomes a range the user can
see.

## Auto strength

*(JW)* A slider above the drawer scaling the whole auto vector. When the user
changes any individual value, it changes to read **"edited [show auto]"** —
where `[show auto]` reveals what Auto had proposed.

## Per stack and per frame

*(JW: "I want both options.")* Auto button on the stack drawer applies across
the stack; per-frame Auto also available. Per-stack matters because running
Auto independently across near-identical frames makes them flicker relative to
each other — something Lightroom handles badly.

## Semantic tags

*(JW's list, 2026-08-09)* — starting vocabulary, not final:

`outdoor`, `daylight`, `wide`, `tall`, `indoor`, `low light`, `night`,
`backlit`, `sun`, `face`, `faces`, `landscape`, `silhouette`, `low-key`,
`studio`, `clown`, `flower`, `flowers`, `macro`, `single-subject` (where one
subject — flower, person, whatever — is most of the frame).

Note these are a mix of three different things, which probably want different
detectors: **camera facts** (wide, tall, low light, night — all derivable from
EXIF with no model at all), **scene descriptions** (outdoor, landscape,
backlit, silhouette, low-key, studio), and **subject identification** (face,
flower, clown, macro, single-subject).

The EXIF group is free and needs no runtime. JW's own collection names
("Sunrise, April 1", "Craggy Sunset", "PRHS Prom", "Safari") give a labelled
evaluation set for checking the rest.

**Modern practice uses continuous embeddings, not hard categories** — a hard
label creates a cliff for a portrait *in* a landscape at golden hour. Suggested
shape: condition on the embedding, show the tag as the human-readable
explanation. Embeddings are shared with the grouping rewrite (#81), so this is
infrastructure paid for twice.

## Bounding boxes

*(JW: "I wouldn't be against boxes for the tags but you'll have to look at how
hard that is and how many of the tags can have boxes.")* **Not yet
investigated.** Faces are the easy case and the highest value. Scene-level tags
(outdoor, night, low-key) have no meaningful box. Needs a real look before
committing.

## Sharpness and skin

*(JW: "I would encourage you to set sharpness, etc. I'm terrible at that.
Particularly for skin.")* An explicit invitation to make these calls rather
than surface them — noted here so a later session doesn't mistake it for
something to ask about. Skin-aware sharpening depends on face detection above.

## Open, not decided

- **Which sliders Auto touches.** Lightroom's Auto uses eight (Exposure,
  Contrast, Highlights, Shadows, Whites, Blacks, Vibrance, Saturation) and
  deliberately avoids Clarity/Texture/Dehaze. That is a prior, **not** a rule —
  an earlier session wrongly presented copying it as settled. We have
  `encrisp`, which Adobe has no equivalent for, and no reason to inherit their
  scope.
- **Explicit black/white point sliders.** JW: "not sure what you mean, but
  interested to see it implemented." Stage 1 computes these internally and has
  nowhere honest to put them.
- **Colour-space alignment with Lightroom** — see #TBD; deferred deliberately.
