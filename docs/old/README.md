# docs/old — finished plans, kept for reasoning only

**You do not need to read anything in this folder to work on Storylight.**
Skip it on init; nothing here describes current behaviour.

These are implementation plans that have fully landed. They are retained
because the *reasoning* and the *verified API facts* in them are expensive to
re-derive (exact wgpu/tauri/rusqlite behaviours checked against the local crate
sources, and the trade-offs behind decisions that are now just "how it is").
They are **not** a description of the code as it stands — where one contradicts
the working tree, the working tree is right.

Read @README.md, @ARCHITECTURE.md, and @docs/app.md instead. Open a file here
only when you are re-opening the specific question it settled.

| Doc | Landed | Settled |
|---|---|---|
| ASYNC-AND-MEM-FOUNDATION-PLAN.md | 2026-08-08 (`93e16c1`…`1d01b8b`) | GPU demosaic, the `thumb://` protocol, the SQLite catalog + develop persistence + XMP sidecars |
| TODO-2026-08-29.md | imported 2026-08-30 | The todo list as it stood when it moved into the dev store; read-only history, **editing it changes nothing** (the live list is the dev store, @TODO.md) |
| TODO-done-2026-09.md | archived 2026-08-23 | Finished TODO.md items (#42, #44, #48, #49, #82, #91, #98, #99, #105, #108, #113, #127–#130, #143) and the old 2026-08-15/16/22 status blocks, full text |
| decisions-2026-10.md | cut out 2026-10-11 (#286) | The October 2026 session decisions with their reasons and how to reverse each, cut whole from `docs/DECISIONS-TO-REVIEW.md`; read-only history, not rules. JW's own rulings from it are in `docs/DECISIONS.md` |
