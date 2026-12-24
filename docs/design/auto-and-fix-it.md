# Auto and Fix it — design notes

Status: **agreed shape; Auto is built, Fix it is not.** Conversation 2026-08-09 (JW + Claude).
Built since: Auto fix with its Strength slider (#71, #737, in the stack drawer's Utilities
menu); the model-free semantic tags (todo #120, 2026-08-22) and the people and face tags
and boxes from the local model runtime (ort in crates/vision, #80: `tags.rs`, `subjects.rs`,
`presenter.rs`; drawn in the Analysis view) — see "Semantic tags" below. Not built: Fix it
(a corrected picture from a model), the other scene tags, skin-aware sharpening. Decisions are attributed per
@docs/design/task-system.md §12 — who decided, why, what would reverse it.

## The two buttons

Both live in the stack drawer.

| | Auto | Fix it |
|---|---|---|
| Output | slider values | a corrected picture |
| Visible in the panel | yes | partly — via the sliders it recovers |
| Undoable | yes | yes |
| Writes to sliders | yes | **as much as it can** (see below) |
| Buildable today | built | not yet: the runtime exists (#80), what blocks it is the teacher model and its licence (see docs/old/decisions-2026-10.md) |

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
  residuals won't match each other. *Proposal (Claude, not a JW decision):*
  per-stack Fix it avoids this. Unverified — would reverse it: a per-stack run
  that still leaves visibly different residuals frame to frame.
- A sidecar read elsewhere gets the slider part but not the residual.

The consolation is that the residual is now *small and meaningful* rather than
the whole edit — and it is exactly the mask signal described above.

**Open question for JW:** where does this per-pixel leftover layer sit in the
mask model proposed in @docs/design/masking.md §6? Options include a raster
mask type of its own (rec 5's fallback), converting it to ordinary named masks
(rec 4/5), or a separate non-mask layer. Its persistence also meets rec 7
(masks as catalog rows, not forced into XMP). Mirrored in masking.md.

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

**Where it's stored (Tech Lead, 2026-10-10, #71):** an optional field on the
photo's DevelopEdit, `auto: { proposed: {the 8 Auto sliders}, strength }`. It's
written in the same change as the sliders, so undo and redo carry it, and
there's no table or schema step.
- `proposed` is the full-strength vector. Strength scales each slider from its
  neutral, rounded as the slider rounds. "Edited" means any of the 8 differs
  from round(proposed × strength).
- After an edit, dragging strength re-applies the proposal to Auto's 8
  sliders only, as one undo step. The other sliders stay as they are, and so does white balance, except Auto WB's own move
  (below). `[show auto]` reveals the proposal without applying it.
- **Auto WB (#739, JW 160, 2026-11-08, amends the above; its gate is SUPERSEDED by JW 360 of 2026-12-12, #1069: white balance on every photo).** `auto` gains `wb: { shot_k, temp }` on a frame the gate took, and `proposed` gains
  `temp` (the full-strength Temp) and `tint` (0). The gate is a raw of ISO 1600 or more whose reading (`auto::log_mean`) is -1.6 stops or darker;
  an ungated frame's proposal holds no white balance and Auto leaves its white balance alone. On a gated frame Temp is pulled 25% of the way
  from the as-shot light (`shot_k`, from `color::daylight_weight`: 2856 K at 0 to 6504 K at 1, mired-linear) toward 3200 K IN MIRED, Tint 0
  (`auto::wb_temp`; the rule and its table are under 'Auto WB measure table'). It is part of Auto's one undo step and scales with the strength
  (the share of the way is `0.25 x strength`, in mired, so the Temp at another strength is found from `shot_k`, not scaled from 0). "Edited"
  compares Temp with `wb.temp` (the Temp Auto put at its strength) and Tint with 0. Dragging strength moves Temp and Tint only while they are
  still what Auto put; once a hand has moved either, the strength leaves them alone. It is the card's 'White balance' box (#869) and, with
  the import box 'Auto white balance' (#798), runs on import. `auto::VERSION` is 2 (the record's `options` now has `wb`, and its proposal
  `shot_k`).
- **The button is "Auto fix", under Utilities, with a Strength slider beside it (JW, 2026-10-11, #737).** In the stack
  drawer's Utilities panel the slider sits right under "Auto fix: whole stack" and "Auto fix: selected photos"
  (JW: "Actually, can't hurt. Just put it underneath or to the side of the 'auto fix' button in the 'utilities' panel").
  Auto fix puts that percent of the proposal on the sliders in the same single request (`develop.auto.run { strength }`,
  100 when left out), and keeps the whole proposal, so Develop's Auto fix strength can raise it later. Develop's
  Utilities row is "Auto fix" too and uses the same value. The value is remembered on this computer.
  **Superseded 2026-12-12 (JW, #1068: "auto fix and auto both appear in develop which is pretty stupid"):** one name, "Auto", everywhere: Develop has the Auto button and its card (Strength in the card), no Utilities row; the stack drawer says "Auto: whole stack" and "Auto: selected photos"; the history says "Auto on N photos", and Develop has ONE Strength, the card's: moving it after a run re-scales that run, and it is the next run's strength (Tech Lead 4377).
- Auto again overwrites the field and Reset clears it. Per-stack Auto writes
  the same proposal to every frame.
- Copy and paste, vibes and the sidecar's crs: mapping all leave it out.

## Refit on batch C (2026-10-11, #734)

Fit set: the 27 Lightroom Auto (As Shot) exports whose tags say so (`tools/lr-calibration/auto_set.py` builds it from the crs: tags,
not the names, and finds each raw by name and capture time), scored with `examples/auto_fit.rs` and `tools/lr-calibration/auto_refit.py`.
Mean dE76 against Lightroom's Auto, middle 60%, 256 px: unedited 13.91; the shipped constants 11.30; Lightroom's own slider values put
on ours 10.73 (the floor; the rest is render differences and lens correction); the leave-one-out recipe 11.25.

- **The whole gap is Exposure.** Lightroom's Exposure with the median of the other sliders scores 10.71; our Exposure with Lightroom's
  other sliders scores 11.28. The other seven sliders hardly change dE whatever their values.
- **Exposure follows how bright the photo is and nothing else we measured.** A line through the mean log luminance has a leave-one-out
  error of 0.17 EV (largest 0.66); no pair of statistics (percentiles, clipped shares, chroma, spread, highlight headroom from a
  render two stops darker) beats it by more than 0.01 EV.
- **Whites follow no statistic**: the best single one (spread of the stops) cuts the leave-one-out error by 5%, highlight headroom by
  less. Whites are -33 .. +50 in Lightroom's Auto with no image statistic we have behind them. Shadows, Blacks and Saturation do
  follow one (p05, p01, chroma; 20-36% lower error) but fitted per slider they score worse in dE (11.38) than the medians (11.25).
- **So**: refit the Exposure line and the medians (`-0.24 - 0.30 x`; Contrast 6, Highlights -65, Shadows 55, Whites 6, Blacks -18,
  Vibrance 20, Saturation 4): 11.18 in sample against 11.30 for the shipped constants. A gain of 0.1 dE at most.

## Auto WB measure table (2026-10-11, #734)

**SUPERSEDED 2026-12-12 by JW 360: "Auto should ALWAYS correct both the color AND the light tabs." (#1069).** The ruling below was
the Tech Lead's, never JW's ("I NEVER said that"); Auto now corrects white balance on every photo, judged against JW's own corrections.

**Ruling (Tech Lead, 2026-10-11): Auto keeps WB as shot; grey world retired; stage frames go to JW's side by side before any estimator.**
The measuring example (`auto_wb.rs`, with the grey-world estimate in it) was removed after the table was taken; it is in the history of the
#734 branch. `auto_set.py` still writes the as-shot / Auto WB pairs (`auto_wb_pairs.tsv`) for the side-by-side page and for any later estimator.

`examples/auto_wb.rs` (since removed, see the ruling above) on the 31 raws that have both a Lightroom as-shot export and an Auto WB + Auto export (`auto_set.py` writes the pairs).
Storylight's Temp and Tint are relative gains, Lightroom's are Kelvin and tint, so each is compared by what it does to the picture: the move
of the middle 60%'s mean a* and b* from the as-shot cast, and the dE76 of the render against Lightroom's Auto WB export (the Auto WB export's own
sliders on every render). The estimate is a grey world over the mid-tone, low-chroma pixels (LightCraft's idea) through
`color::white_balance_for_neutral`.

- **A grey world does not reproduce Lightroom's Auto WB.** Its a* move correlates 0.49 with Lightroom's, its b* move -0.04; the b* moves have
  the same sign on 17 of 31 photos (chance). Lightroom's moves are larger (mean |b*| 7.7, ours 3.0).
- **It is worse than leaving the white balance as shot**: mean dE76 to Lightroom's Auto WB export 14.67 with the estimate against 13.75 as shot.
  Gating on the estimate's confidence (the share of pixels that qualified, 0.15 and over) does not rescue it: 3 of 14 such photos improve.
- **What Lightroom's Auto WB does, in its own units**: it moves Temp by a median of +50 K but 500 K in either direction (range -4450 to +1400; the
  big drops are tungsten and stage light taken toward 2850-3250 K), and it sets Tint to 0 on most photos (as-shot tint median +12, Auto median 0).
- **Twilight**: on _T1A5864 (blue hour) Lightroom's Auto WB moves Temp 5850 to 6750 K, b* by +2.3, and the estimate by -2.0 (the wrong way); neither is a large move.
- Scene facts per photo (mean chroma of the brightest tenth, top-third blue sky share, mean stops, and ISO, aperture, shutter and hour in
  the pairs file): by eye, the big Lightroom moves are the dark indoor and stage frames at ISO 1600 to 12800; the chroma and sky facts did
  not separate them (not fitted).

### The gate for a partial cooling (2026-10-11, #739)

JW judged the side by side (as shot next to Lightroom's Auto WB) on the 9 frames where Lightroom moved Temp by 1000 K or more: Lightroom's
version good or better on 6160, 7420, 7405; fine either way on 6246, 6115, 4883; too cool on 3152 and 7407; still too warm on 3445. So: cool the
dark, high-ISO indoor and stage frames, by less than Lightroom does, and leave every other frame as shot. The measure, on the same 31 pairs (no
build): which frames could a gate of ISO and darkness (mean stops from middle grey of the neutral render) let through?

| gate | gated | of the 9 big moves | of the 7 that Lightroom cooled | wrongly let through |
|---|---|---|---|---|
| ISO 1600 or more AND mean stops -1.6 or darker | 10 | 7 | 6 | 3 |
| ISO 1600 or more only | 12 | 8 | 7 | 4 |
| ISO 2000 or more AND stops -2.5 or darker | 2 | 1 | 0 | 1 |

Tightening past -1.6 stops loses hits faster than it drops wrong ones; no ISO or stops threshold reaches 7 of the 9 with at most 1 wrong.
The best gate's 10 frames (a wrong one is a frame where Lightroom moved Temp by under 1000 K):

| frame | ISO | stops | Lightroom Temp (K) | |
|---|---|---|---|---|
| _T1A6160-3 | 12800 | -2.26 | 7300 to 2850 | hit |
| _T1A3445 | 8000 | -1.69 | 6500 to 4550 | hit |
| _T1A7407 | 1600 | -3.57 | 4050 to 2950 | hit |
| _T1A7420 | 2500 | -2.05 | 4350 to 3250 | hit |
| _T1A6246-4 | 12800 | -2.24 | 6100 to 5050 | hit |
| _T1A7405-5 | 2000 | -2.43 | 4050 to 3000 | hit |
| _T1A6115-4 | 12800 | -3.11 | 5200 to 6500 | hit (Lightroom warmed it; JW: both fine) |
| _T1A1081-2 | 8000 | -2.38 | 3350 to 2850 | wrong (-500 K) |
| _T1A7295 | 6400 | -4.02 | 4000 to 3650 | wrong (-350 K) |
| _T1A7251-3 | 12800 | -2.24 | 4350 to 4500 | wrong (+150 K) |

Missed: _T1A3152 (ISO 4000, stops -0.24; Lightroom -1200 K, and JW found it too cool) and _T1A4883-2-2 (ISO 160, stops +0.31, Lightroom
+1400 K; JW: fine either way). The darkness number cannot see 3152, but JW does not want 3152 cooled that far anyway.
The three wrong ones are frames where Lightroom moved little; an estimate that moves them little too costs little. By the todo's stop
condition (no gate catches 7 of the 9 with at most 1 wrong) the measure stops here until the Tech Lead decides whether this gate is good
enough, or what else could tell a stage frame from a daylight one (the hour of the shot, the brightest tenth's chroma and the sky share did
not separate them by eye).

#### The amounts (2026-10-11, #739): no fraction passes

`examples/auto_wb.rs` (committed in f7bd65d and removed in the next commit) renders each of the 31 raws with the Auto WB export's eight sliders and
only the white balance changed, at 256 px, and holds the render against Lightroom's Auto WB export (mean dE76 over the middle 60%). Two estimates
of the light's colour, each made neutral by `color::white_balance_for_neutral` and then applied 50, 75 or 100% of the way: **grey** (mean linear
colour of the mid-tone, low-chroma pixels) and **bright** (mean linear colour of the brightest tenth that is not clipped). The fraction scales the
colour's log-ratio to grey, which is linear in mired (Wien's approximation), not the gains. b* is the middle 60%'s mean b* move from the as-shot
render, against Lightroom's own (negative is cooler).

| frame (gated) | LR b* move | dE as shot | grey 50 / 75 / 100 | grey b* at 100 | bright 50 / 75 / 100 | bright b* at 100 |
|---|---|---|---|---|---|---|
| _T1A6160-3 | -39.0 | 37.26 | 39.69 / 41.02 / 42.40 | +4.4 | 37.26 / 37.26 / 37.26 | 0.0 (refused) |
| _T1A7405-5 | -13.7 | 18.14 | 16.03 / 15.05 / 14.14 | -5.2 | 14.62 / 13.23 / 12.36 | -8.4 |
| _T1A7407 | -12.2 | 13.07 | 11.52 / 10.79 / 10.11 | -2.9 | 9.49 / 8.17 / 7.52 | -7.6 |
| _T1A6246-4 | -8.5 | 20.70 | 21.34 / 22.05 / 22.97 | -0.9 | 19.96 / 19.89 / 20.01 | -3.8 |
| _T1A7420 | -8.0 | 12.97 | 12.15 / 11.87 / 11.69 | -1.0 | 11.78 / 11.28 / 10.83 | -2.7 |
| _T1A3445 | -7.8 | 11.96 | 10.34 / 9.60 / 8.91 | -3.0 | 12.04 / 12.09 / 12.13 | +0.1 |
| _T1A6115-4 | +13.1 | 10.99 | 12.70 / 14.19 / 15.97 | +4.3 | 11.54 / 12.01 / 12.59 | +2.1 |
| _T1A1081-2 (wrongly gated) | -8.1 | 15.19 | 17.24 / 18.78 / 20.62 | +2.0 | 15.19 / 15.19 / 15.19 | 0.0 (refused) |
| _T1A7295 (wrongly gated) | -1.6 | 13.78 | 14.15 / 14.36 / 14.59 | -1.7 | 14.26 / 14.59 / 14.97 | -3.3 |
| _T1A7251-3 (wrongly gated) | +2.8 | 10.18 | 10.64 / 10.93 / 11.24 | -1.0 | 11.51 / 12.28 / 13.12 | -4.4 |

Over the 10 gated frames the mean dE as shot is 16.42; grey 16.58 / 16.86 / 17.26, bright 15.76 / 15.60 / 15.60. Either estimate improves 4 of the 10, and
its b* move has Lightroom's sign on 7 (grey) or 6 (bright) of the 10. Against the Tech Lead's condition for the three wrongly gated frames (each
no further from Lightroom's Auto WB export than as shot, and not moving the opposite way to Lightroom's small move): **no fraction of either
estimate passes**. Grey makes 1081, 7295 and 7251 all worse at every fraction (and moves 1081 the wrong way); bright makes 7295 and 7251 worse
and does not move 1081 at all (it refuses, as it does on 6160). On the frames JW cared about, bright at 100% lands warmer than Lightroom on
7407 (-7.6 against -12.2) and grey cools 3445 (-3.0), but neither does both. Stop, as the todo says; nothing is built into Auto fix. The gate's
threshold was fitted on these same 31 frames, so a gate that passed here would still be only JW's eye to confirm.

#### A fixed prior instead of an estimate (2026-10-11, #739)

The Tech Lead's last try: no image estimate, but on a gated frame pull Temp from the as-shot value toward 3200 K (Lightroom's own targets on these frames
cluster at 2850 to 3250 K) by 25, 50 or 75% in mired, Tint unchanged. Two examples (`as_shot_k.rs`, `auto_wb_prior.rs`, committed in 4ab064a and removed
in the next commit) measured it on the same 31 raws.

**As-shot Kelvin at run time.** `color::daylight_weight` (where the as-shot multipliers put the light between the camera's tungsten and daylight
matrices, mired-linear, 2856 K to 6504 K) is within 200 K of Lightroom's as-shot Temp on 30 of 31 frames, median error 58 K. The miss is _T1A6160
(Lightroom 7300 K; ours stops at 6504 K, the top of the range).

**The prior.** The Temp that moves the light from the as-shot Kelvin to the target one is found through the blackbody colour of each (the patch that should
become neutral is rgb(target) / rgb(as shot); with Tint 0 its Temp is (b - r) / (r + b) / 0.3). Scored as before (middle 60%, dE76 to Lightroom's Auto WB
export, the Auto WB export's sliders on every render), on the 10 gated frames:

| frame (gated) | as-shot K | LR b* move | dE as shot | prior 25 / 50 / 75 | b* move 25 / 50 / 75 |
|---|---|---|---|---|---|
| _T1A6160-3 | 6504 (LR 7300) | -39.0 | 37.26 | 31.04 / 29.33 / 29.33 | -9.9 / -15.5 / -15.5 |
| _T1A7405-5 | 4011 | -13.7 | 18.14 | 15.52 / 13.35 / 12.21 | -3.1 / -6.2 / -9.1 |
| _T1A7407 | 4003 | -12.2 | 13.07 | 10.65 / 8.57 / 7.35 | -2.6 / -5.1 / -7.6 |
| _T1A6246-4 | 6257 | -8.5 | 20.70 | 16.64 / 16.20 / 16.20 | -7.5 / -11.8 / -11.8 |
| _T1A7420 | 4299 | -8.0 | 12.97 | 10.60 / 9.55 / 10.52 | -3.6 / -7.1 / -10.4 |
| _T1A3445 | 6504 | -7.8 | 11.96 | 8.49 / 11.05 / 11.05 | -6.7 / -10.6 / -10.6 |
| _T1A6115-4 (LR warmed it) | 5298 | +13.1 | 10.99 | 14.64 / 18.44 / 18.44 | -5.8 / -10.2 / -10.2 |
| _T1A1081-2 (wrongly gated) | 3345 | -8.1 | 15.19 | 14.49 / 13.84 / 13.23 | -0.9 / -1.7 / -2.6 |
| _T1A7295 (wrongly gated) | 3962 | -1.6 | 13.78 | 14.32 / 15.30 / 16.54 | -2.2 / -4.4 / -6.5 |
| _T1A7251-3 (wrongly gated) | 4324 | +2.8 | 10.18 | 12.88 / 16.08 / 18.99 | -4.2 / -8.1 / -11.3 |

Mean dE over the 10: 16.42 as shot; 14.93 / 15.17 / 15.39 for the prior at 25 / 50 / 75%. It improves 7 of the 10 at every fraction and has Lightroom's b* sign on 8.
(Past 6504 K the frames at the top of the range, 3445 and 6160, hit the end of the Temp slider at 50%, so 50 and 75% are the same render.)
On JW's frames the prior does what he asked at every fraction: cooler than as shot on 3445, 6160, 7420 and 7405, and warmer than Lightroom on 7407 (b* -2.6 to -7.6
against Lightroom's -12.2). It also cools 6115, which Lightroom warmed (JW: fine either way), and makes it worse.

**The Tech Lead's rule for the three wrongly gated frames** (each no further from Lightroom's Auto WB export than as shot, and never the opposite way to Lightroom's
own small move): **no fraction passes**. _T1A1081 improves (dE -0.7 / -1.4 / -2.0) and moves the right way; _T1A7295 gets worse (+0.5 / +1.5 / +2.8) though in
Lightroom's direction; _T1A7251 gets worse (+2.7 / +5.9 / +8.8) and moves opposite to Lightroom (Lightroom warmed it by 150 K). _T1A7251 is not separable by the
gate: its ISO (12800) and mean stops (-2.24) equal those of _T1A6246, which Lightroom cooled by 1050 K. By the todo's own condition #739 is dropped here; the
prior itself beats as shot on the gated frames on average, which the Tech Lead may weigh against the two worse false gates.

#### Built as Auto's White balance part (2026-11-08, #739)

JW saw the rule (as shot | ours | Lightroom's) on his frames and said yes: "Is it magically better? No but it's good enough." It ships as shown:
**the gate is ISO >= 1600 AND a reading <= -1.6 stops, and the pull is 25% of the way from the as-shot light to 3200 K in mired, Tint 0** (`WB_MIN_ISO`,
`WB_MAX_STOPS`, `WB_PULL`, `WB_TARGET_K` in `crates/pipeline/src/auto.rs`; `wb_gated`, `shot_kelvin`, `wb_temp`). The stops are Auto's own reading (the mean of
log2(Y / 0.18) over the picture, pure-black pixels left out, measured with the white balance the frame has) where the measuring example read a neutral render;
they differ by a hair, and the gate was fitted on the same 31 frames either way. On 7295, 7251-3, 6115-4 and 3152 JW wanted MORE than 25%, Lightroom's or
between; that is left for later tuning from his own corrections (the gap between Auto's Temp and his final one, in #864's record: `auto_runs.proposal` holds the
Temp and `shot_k`), not a new guess now. The three wrongly gated frames (1081, 7295, 7251) are still gated: this gate is JW's eye to judge, as the
paragraphs above say.

## What has been tried for a better Auto (read this before proposing one)

Written 2026-12-23 by the Tech Lead, after JW: "I want a better auto but it seems very difficult". Every route below was
measured. The numbers and scripts are outside the repo, under `<research>` in the folder named for each todo.

**On raws, better slider values have not made a better picture, six times over:**

| Tried | On | Result |
|---|---|---|
| Refit of the Exposure line and the medians (#734, above) | 27 raws | 11.18 against 11.30 dE. Lightroom's own values on our render score 10.73, so there is half a dE to gain at most |
| Each slider following a statistic of the photo (#734) | 27 raws | lower slider error on Shadows, Blacks, Saturation; a worse picture (11.38 against 11.25) |
| A ridge on histogram and zone statistics, per slider (#749 stage A) | 299 raws | lower slider error on nine of ten sliders; did not beat the recipe in the picture |
| An embedding of the photo as a feature (#749 stage A) | 299 raws | added nothing |
| JW's first edits in a shoot predicting the rest (#749 stage B, @docs/design/auto-from-jw-edits-749b.md) | 1,125 of JW's own edits | no better than leaving Auto alone |
| Checking Auto's own result and backing off (#1139) | 35 raws, 15 finished files | never fires on a raw; on finished files it catches crushed darks only |

**What Lightroom's Auto does, on 367 of JW's raws** (the crs: tags of his Auto exports, `<research>\1139\lr-auto-367`):
Contrast (4 to 7), Vibrance (about 20) and Saturation (3 to 6) are constants. Highlights, Shadows, Whites and Blacks move
with the photo, typically 8 to 13 units from their medians (-65, +49, +13, -21) and up to 40. So "the sliders barely
move except Exposure" (the header of `pipeline/src/auto.rs`) is right for three of the seven and loose for four.

**What JW does after Lightroom's Auto** (his catalog, read-only; `jw_corrections.txt` in the same folder):
- Of 874 raws he picked or rated and ran Auto on, he changed tone or white balance by hand on 432: half.
- When he changes a slider it is by a lot (median 17 to 26 units, Exposure 0.57 EV) and in both directions.
- His changes to one slider say nothing about another (every correlation under 0.2; six equal axes). There is no
  "brighter or moodier" pair of versions that would cover them.
- One lean: Highlights. The less Auto pulled them down, the more he does (r = -0.40). A fixed strong Highlights is
  nearer his taste than Lightroom's varying one.
- JW, 2026-12-23, looking at his own finished edits: "some of those photos are styled artistically". The half he
  changes is choice, not correction, which is why no statistic predicts it.

**Content does not predict his changes either** (2026-12-23; JW: "Can you look at those adjustments after considering
content?"; `content.txt` in the same folder). The same 1,125 photos, joined to what Storylight's catalog holds for each:
- Tags (person, face, no-people, sky, night, sunset, waterfall, studio, animal and more), camera facts, picture
  statistics and Auto's own values, each alone and all together, in a ridge held out one shoot at a time (139 shoots):
  no slider's change is predicted (share of variation explained -0.05 to +0.09), the direction of a change is called no
  better than always guessing his usual one (Exposure 73% against 67% with everything, the rest equal), and whether he
  touches the tone at all is not predicted (79% against 79%).
- By eye: the Tech Lead looked at the cameras' own previews of 48 photos, 24 where he raised Exposure by half a stop
  or more after Auto and 24 where he lowered it, unlabelled, with Auto's values shown, and called 27 of 48. A rule on
  Auto's exposure alone calls 27 or 28. He brightened several dark bar, stage and fire pictures well past Auto, where a
  "keep night dark" rule goes the wrong way.
- Small leanings by content do exist across shoots, each a few units: on faces Vibrance -5 and no extra Contrast; with
  no people Contrast +7 and Saturation +3; sunsets Saturation +5; night Shadows +12; high-contrast scenes Whites -15.
  They are far smaller than a typical change (17 to 26 units) and did not improve the held-out prediction.
- Limits: the eye test saw the camera's preview, not Lightroom's Auto result; 48 photos and one slider; the tags are
  coarse. A learned image embedding on these 1,125 has not been tried (stage A's was against Lightroom's Auto, not his
  changes).

**Where Auto is wrong today:** finished files. It was worse than nothing on 12 of 15 JPEGs and scans (#1139, #1131).
So since #1143 (JW 461f) Auto leaves a photo that isn't a raw alone, through every way in, and says so; a DNG is a raw.
A better Auto for finished files is #1140.

**So:** do not spend more on predicting the eight sliders for raws. What is left is either the files Auto was never
fitted on, or work the eight sliders cannot do (local adjustments: 463 of JW's 2,028 hand-edited photos have masks), or
the render itself (the 10.73 above is our picture against Lightroom's from the SAME slider values; part of it is their
lens correction and white balance, the rest has not been split out).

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

The EXIF group is free and needs no runtime. **Built 2026-08-22 (#120)**,
derived on read, never stored: camera-fact tags in
`ingest::capture::tags_from_exif` and develop-state tags in
`library::tags_from_stats`. The built names differ from the list above:
camera facts are `wide`/`tall`, `wide-angle`/`telephoto`, `low-light`,
`long-exposure`/`action`, `daylight`/`night` (hyphenated `low-light`; lens
and shutter tags added). The 12 develop-state tags are new, not on JW's list:
`underexposed`/`overexposed`, `blown-highlights`/`crushed-blacks`,
`flat`/`high-contrast`, `low-key`/`high-key`, `muted`/`vivid`,
`warm-cast`/`cool-cast` — so `low-key` landed as a histogram fact rather than
a scene description. **People tags are built too** (2026-08-29, the person and face detectors on the runtime, #80):
`person`, `people`, `face`, `no-people`, plus animals and a few objects (`subjects::tags_of`). The
scene descriptions and other subject tags (flower, clown, macro, ...) still need a scene model;
none is chosen. JW's own collection names
("Sunrise, April 1", "Craggy Sunset", "PRHS Prom", "Safari") give a labelled
evaluation set for checking the rest.

**Modern practice uses continuous embeddings, not hard categories** — a hard
label creates a cliff for a portrait *in* a landscape at golden hour. Suggested
shape: condition on the embedding, show the tag as the human-readable
explanation. Embeddings are shared with the grouping rewrite (#65, CLIP-embedding grouping), so this is
infrastructure paid for twice.

## Bounding boxes

*(JW: "I wouldn't be against boxes for the tags but you'll have to look at how
hard that is and how many of the tags can have boxes.")* **Person and face boxes exist** (stored by the subject passes with the face
landmarks, `presenter.rs`, and drawn over the photo in the Analysis view, `ui/analysis.js`). Boxes
for the other tags are not investigated, if JW wants them: scene-level tags (outdoor, night,
low-key) have no meaningful box.

## Sharpness and skin

*(JW: "I would encourage you to set sharpness, etc. I'm terrible at that.
Particularly for skin.")* An explicit invitation to make these calls rather
than surface them — noted here so a later session doesn't mistake it for
something to ask about. Face detection is built (YuNet and the eye models), and a judged face's own
sharpness already replaces the whole-frame value in the rank; skin-aware sharpening in Develop is not built.
The same detector best-of-stack uses for eyes-open
(@docs/design/best-of-stack.md "Face model plan"); one shared design.

## Open, not decided

- **Which sliders Auto touches** (blocks #71). Lightroom's Auto uses eight (Exposure,
  Contrast, Highlights, Shadows, Whites, Blacks, Vibrance, Saturation) and
  deliberately avoids Clarity/Texture/Dehaze. That is a prior, **not** a rule —
  an earlier session wrongly presented copying it as settled. We have
  `encrisp`, which Adobe has no equivalent for, and no reason to inherit their
  scope.
- **Explicit black/white point sliders.** JW: "not sure what you mean, but
  interested to see it implemented." Stage 1 computes these internally and has
  nowhere honest to put them.
- **Which teacher model, under what licence.** The bridge above needs a
  pixels-out teacher; none is chosen, and its licence decides whether its
  labels can train a model we ship. Blocks Fix it and the manufactured
  training data.
- **FiveK dataset terms.** Whether MIT-Adobe FiveK's licence permits training
  a model shipped in Storylight has not been checked. Blocks training Auto on
  it.
- **Colour-space alignment with Lightroom** — deferred deliberately. Colour
  profiles (camera matrix + Adobe DCPs) shipped 2026-08-15; see
  @docs/design/color-profiles.md.
