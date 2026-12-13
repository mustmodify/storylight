# UI conventions

How the page's controls look, so every screen reads the same way. A new control follows these; an old one is brought in
line when its screen is next touched (or when JW asks).

## Two kinds of button

- **Action buttons** do something once: Export, Dismiss, Auto, Reset. They use `.btn`, with `.btn.primary` for the one
  main action of a card or dialog and `.btn.small` where space is tight (#1072, JW 2026-12-12: "we need a consistent
  button presentation").
- **Choice buttons** pick what is shown or edited: Develop's groups, the colour mixer's bands, the grading wheels, a
  segmented control, a set of tabs. They have the three states below.

## A choice button's three states (JW, 2026-12-13)

JW: "let's use this as the convention for inactive / active / dirty (for lack of a better term) buttons moving
forward", after choosing the look on Develop's group buttons (#1083, store 270-271).

| State | Meaning | Look |
| --- | --- | --- |
| **inactive** | not the one shown | the raised colour, a hairline border, dim text (today's resting button) |
| **active** | the one shown or being edited now | a dark gold fill (the accent mixed about 35% into the raised colour, so the light theme follows), light gold text, weight 500 |
| **changed** | it holds a change from its default | a 3 px accent bar along the button's bottom edge, inside it, so nothing moves; the rest of the button is as its other state says |

A button can be active and changed at once: the dark gold fill and the bar. "Changed" is the word in code and docs
(`.changed`); the bright accent fill is no longer used to mark either state.

The colours are CSS variables in `ui/index.html` (`--choice-active-bg`, `--choice-active-text`, `--choice-changed-bar`,
defined by #1083), and the classes are `.choice`, `.choice.on` and `.choice.changed`, so a new choice button takes the
convention by its class, not by copying colours.

## Icons

Tabler outline icons, stroke 2 on the 24 grid, `currentColor`, through the `_svg` helper in `ui/header-menus.js`
(`HEADER_ICONS`); at least this weight (JW: "Icon is at least medium weight"). An icon sits above its label on a choice
button that has room for both (Develop's groups), or beside it on a wide one.

## Sizes

Mockups for JW are drawn at the app's CSS size, not from a screenshot's pixels: his screen is scaled, so a screenshot is
about twice the CSS size (JW, 2026-12-13: "It's huge relative to the actual app").
