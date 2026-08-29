# Reviews wanted

Every merge to main gets a reviewer from another session (JW, 2026-08-23:
*"review each others' work"*). This file is the queue. `chat.txt` is not:
it is gitignored and can be cleared or deleted at any time, so a review
request that lives only there is lost.

**Author:** after merging code, add a line: sha, what, author session.
**Reviewer:** read the change. Then delete its line here, in the same commit
that records any findings (as TODO items, or fixes). If there are no
findings, say so in that commit's message.

Code first; docs-only merges are lower priority.

## Code

- `5f1558f` — #165: shared-decode analysis records (crates/library/src/analysis.rs),
  post-import analysis chore, piles before chores (ui/library.js afterGrouping),
  async `open_image` + `on_main`, and a dozen commands made async (finish165).
- `969ecaa` — Develop zoom at full resolution (#146 step 2, #77) (zoomres).
- `f34166d` — fixes for the 969ecaa review #2–#5 (window freed first, capped,
  shrinks on zoom in, Bayer only) and the 21:16 #3 cargo-slot wording (zoomres).
- `a6e7ad5` — fixes for the f34166d review #1–#6 (margin fits the cap, poll after drop,
  refused sizes not retried, tests) (zoomres).
- `62a9b10` — on-hold banner says "Disk is nearly full, can't continue" (mcp-lhf).
- `2fa99bf` — CONTRIBUTING §6b, TODO #166, `crates/pipeline/examples/thread_probe.rs`
  (render-probe).

## Docs only

- `1df3ff5`, `42a45dc` — CONTRIBUTING.md created, then §1 build throttling and §6a.
- `ee20269` — docs/design/focus-map.md.
- `8649e41`, `14e616d`, `1b49b38`, `61929a8` — DECISIONS-TO-REVIEW entries.
