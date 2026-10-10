# Noise reduction controls: a proposal (#78, editing-requirements E0b)

**For the Tech Lead, then JW.** Dev-3, 2026-10-04. A proposal, nothing built. JW's words (2026-09-20): "I find
lightroom's denoise thing confusing so it doesn't have to be simpler, but does have to be more intuitive." Phase 1 is
classical noise reduction; phase 2 is AI (E3). The controls have to hold both.

## Today

The Detail tab has two cards: **Noise reduction** (Luminance 0-100, Color 0-100) and **Sharpening** (Amount, Radius,
Masking), in Lightroom's units. Color is 25 and Amount 40 for a raw, as Lightroom's defaults. Nothing says what a number
does to the picture beyond a tooltip, nothing shows the grain you are judging, and nothing about the AI choice.

## What is confusing in Lightroom (the planner's reading, for JW to confirm)

1. Two places: the Denoise dialog (writes a new DNG, slow, destructive in spirit) and the Detail sliders.
2. No saying how they combine: do the sliders apply after the Denoise? Which wins?
3. A small preview: the dialog's preview is a postage stamp, and noise is judged at 100%.
4. Names that say a method, not an effect: Luminance, Detail, Contrast, Smoothness.

## The proposal

**One card, one place, never a new file.** In the Detail tab the card "Noise" holds everything. The AI denoise (phase 2) is
a choice inside it ("Standard / AI"), not a second dialog; until it exists the choice is not shown.

| Control | Says what changes | Underneath |
|---|---|---|
| **Smooth grain** 0-100 | how much the speckle in brightness is smoothed | `noise_luminance` |
| **Keep fine detail** 0-100 | how much real texture is protected from that smoothing (higher keeps more grain with it) | Lightroom's noise Detail and Contrast, one slider |
| **Smooth colour speckle** 0-100 | how much coloured speckle is evened out, brightness untouched | `noise_color` |
| **Colour speckle: keep small colour detail** | not shown at first; Lightroom's colour Detail and Smoothness | later |

Short names, each with a one-line tooltip that says the effect (as now) and a "Reset" per row.

**A way to judge it, which is what Lightroom's small preview fails at:**

1. **"Look at the grain" button.** One click zooms the view to 100% on the flattest, brightest part of the photo that is not
   the sky's gradient (the same window the measuring examples choose: a smooth area with grain), and back again on the second
   click. Noise is judged at 100%; this is the step people skip.
2. **Hold to compare**: the existing before key (the Before/After toggle) at that spot shows the picture without the noise
   controls only (not without all edits).
3. **Show the noise** (a toggle, off): draws what the controls took away, as a grey image of the difference at 100%, so
   "is it taking detail with the grain?" is visible. An edge in the difference means detail went.

**Defaults:** unchanged (Smooth grain 0, Colour 25 for a raw). A high ISO is offered, not applied: when a frame's ISO is
over a threshold, a small hint under the card says "High ISO: try Smooth grain 30" with a button that sets it. (The number
comes from batch D's calibration, not from a guess.)

**Between phase 1 and 2:** the AI choice, when it exists, adds an **Amount** (non-destructive, cached by content, as E3 says)
and greys the three sliders it replaces, with the line "AI replaces these; the amount blends it with the original".

## What I measured that bears on it (2026-10-04, RCD x noise reduction, `nr_rcd` example)

- Luminance 60 leaves 0.76 to 0.88 of the fine-grain energy at 100% on JW's two high-ISO frames, with either demosaic. At
  ISO 160 it leaves 0.96 to 1.00. So the control is strong only where there is something to remove, which is right, and it
  means the **ISO hint** is useful: the same slider does nothing on a clean frame.
- It takes the same share under RCD and the standard demosaic, so one calibration serves both.

## Not decided (JW's / the Tech Lead's)

1. Is **Keep fine detail** one slider or Lightroom's two (Detail and Contrast)? One is simpler; two may be needed for the
   Lightroom match. Batch D can say.
2. Where does Sharpening sit? Next to Noise in the same card ("Noise and sharpness at 100%") or its own card as now? They
   are judged together at 100%, and each undoes the other (sharpening raises grain); I would keep two cards under one
   "Judge at 100%" strip.
3. The **High ISO hint** and **Show the noise**: wanted, or noise?
4. Names: "Smooth grain" and "Smooth colour speckle" against Lightroom's Luminance and Color. Unique across the app per the
   one-word rule: grep `naming.md` before building (no earlier use of "grain" as a control; "grain" is a measure name in
   `docs/design`).
