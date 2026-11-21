# JW's major decisions

The decisions that shape Storylight, in JW's words with dates. Read this before you reopen one of them: he has answered
it. Only major decisions belong here: ones that fix the product's direction, the architecture, or something expensive to
reverse. Smaller rulings live where they apply: the answered questions in the question store (`question_list {status:
answered}`), the todos, and the design docs. How we work (the hard rules, the roles, talking to JW) is AGENTS.md, not
this file. The product requirements and who decided each are in @docs/SPEC.md section 2.

## The product

- **Pre-release: nothing is sacred until v1** (relayed by the Code Reviewer, 2026-09-26): "We have no production release
  … so nothing is sacred." and "until we lock in a v1, it's fine for sliders and results to shift." Today's catalog,
  edits and caches may change, be re-measured or be rebuilt. Not the photo originals, which are never touched (AGENTS.md).
- **Migrations are fine when reviewed** (2026-11-21): "we are not afraid to add migrations as long as they are
  reviewed", by the Code Reviewer and by a skeptical second dev asking how someone's picture data could be messed up.
  CONTRIBUTING section 4.
- **Exports are the final deliverable** (2026-09-13, item 142): "the exports ARE critical since that's the final
  deliverable." And item 143: "export 100% jpg to a folder specified in config and changeable on the fly."
  @docs/design/export.md.
- **Claude works inside Storylight through its tools, with no chat panel in the app** (2026-09-12, item 120; 2026-09-20,
  item 174): the tools cover culling, editing, measuring and probably masking. **Every change is a command in one
  registry** (2026-09-05: "love it. Let's do it"), which is also what Claude's tools call. @PRINCIPLES.md §6c.
- **Few models** (2026-11-15): "Worried that too many models will bring absurd complexity." Extend or replace a model we
  ship before adding one, and ask JW first (AGENTS.md).
- **Storylight stays GPLv3-or-later** (2026-08-30): "gplv3 is fine". @docs/SPEC.md section 14.

## The architecture

- **Anything blocking the UI requires explicit permission** (2026-11-21): "Anything blocking the UI requires explicit
  permission", JW's own yes for that case. The UI is both the window's thread and the page's (the webview's
  JavaScript): a flood of messages that keeps the page from painting blocks it as surely as a synchronous command
  (#945). @PRINCIPLES.md §6b.
- **How work is sent, in JW's order of preference** (2026-08-29): (a) send and forget, (b) direct message and forget,
  (c) anything that waits, blocks or locks. "messaging is VERY fast and blocking is VERY bad", so a speed argument against
  messaging needs measured numbers for both ways. @PRINCIPLES.md §6b.
- **The catalog is a tree of positioned elements** (2026-08-29): "all elements of a catalog are first class elements with
  position. They can have children that are first class citizens of that set." @docs/architecture/data.md.
- **What the user is doing comes first; background work waits** (2026-08-23): no chores at red, ever; a full disk stops
  tasks; "If I ask for an import, it's user-initiated. Better do it slowly but not as a chore." @docs/async.md.
- **Lightroom interop is a courtesy, not a constraint**: `storylight:Params` is the source of truth, and Lightroom's
  parameters never limit a Storylight feature (README, "Whose decision is it").
- **People and faces count toward the score, found by small models on the CPU in the existing analysis decode**
  (2026-08-29, 2026-08-30): face sharpness, open eyes and blown highlights shape the rank. @docs/app.md (Analysis).
