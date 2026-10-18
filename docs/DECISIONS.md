# Decisions JW has made

His rulings in his own words, dated, with where each one is built. Read this before you reopen a question: if it is here, he has answered it. Where a
ruling was relayed (a session or the Code Reviewer passed it on), the line says so. A ruling is added here only where a source shows his words; what
sessions decided while he was away is in @docs/DECISIONS-TO-REVIEW.md and, for October 2026, @docs/old/decisions-2026-10.md. His rulings on the product
requirements are tagged in @docs/SPEC.md section 2 ("Who decided what").

## Scoring and analysis

- **Blown area counts toward the score** (2026-08-29): "it should count toward the score, obv." A "blown" issue lowers acceptability (which `frame_render`'s
  `min_score` checks) and the exposure sub-score of the rank is capped at the blown score, never raised. @docs/app.md (Analysis).
- **People and faces are detected with RT-DETRv2 r18 and YuNet** (2026-08-29), on the CPU inside the existing analysis decode, stored as an optional field
  with the models that produced it; face and subject problems are named issues that count toward acceptability and may cap the rank's exposure like blown;
  no weights; no penalty for an unmeasured frame or nobody in it; not YOLO. @docs/app.md (Analysis), crates/library `subjects.rs`.
- **Face sharpness affects the rank, with eyes open and blown pixels; RT-DETR stays optional so it can be removed later** (2026-08-30). Dappled light on a
  subject is at most a tag, "super-low priority, not sure we can do a good job with it" (todo #183).
- **Tell lowered lids from closed eyes: "use burst and head tilt"** (2026-08-30): a blink is brief, a deliberate downward look holds.
  @docs/design/eye-state-trial.md ("Burst and head tilt").
- **Blown highlights: "Use raw if present otherwise jpg"** (2026-08-30). `rawcheck::blown_for_scoring`; the Analysis view says which it judged on.
- **One grade letter: "yes shared"** (2026-08-30). `crates/grade` (`storylight_grade::letter`), which both the library's `Score::letter` and metrics'
  `Score::grade` read.
- **One brightness and contrast measurement: "yes consistent please"** (2026-08-30), accepting that scores and tags shift slightly. `tone::ImageStats`
  from the 320 px thumbnail; the Analysis view shows each value once.
- **Tags appear in the Analysis screen** (2026-08-30): "Make sure tags appear in the analysis screen."

## Messaging, grouping and the catalog

- **How work is sent, in JW's order of preference** (2026-08-29): (a) send and forget, (b) direct message and forget, (c) anything that waits, blocks or
  locks; "messaging is VERY fast and blocking is VERY bad", so a speed argument against messaging needs measured numbers for both ways. CONTRIBUTING 6b.
- **Grouping is complete when every photo has an entry** (2026-08-29), replacing the folder-signature marker. @docs/async.md, @docs/architecture/data.md.
- **The catalog is a tree of positioned elements** (2026-08-29): "all elements of a catalog are first class elements with position. They can have children
  that are first class citizens of that set." @docs/architecture/data.md (`entries`, with his rules for the tree).
- **No chores at red, ever** (2026-08-23): the throttle holds a chore at red with no time limit; after 15 minutes of red a banner says background work is
  on hold. **A full disk stops tasks** (2026-08-23): "I'm fine with this", with the banner "Disk is nearly full, can't continue". **Import is an action**
  (2026-08-23): "If I ask for an import, it's user-initiated. Better do it slowly but not as a chore." @docs/async.md.
- **A failed timestamp on a copy is ignored** (2026-08-30, relayed by the Code Reviewer): "If you fail a datestamp, just succeed, no warning, no failure."
  On the principle: "A visible failure DOES beat a quietly unverified import. I just don't care about verifying timestamps. Nor do I care what byte sequence
  the file is written to. Nor do I care whether the file is encrypted. Some things matter, some don't." So a photo's content must be written and flushed or
  the frame fails; its timestamp is not checked (`flush_and_stamp`, crates/ingest).
- **A second move out of a collection that is being moved from waits its turn** (2026-08-30, relayed): "why can't we do both?" Moves out of one source run one
  at a time in the order asked. At exit, with a move running or waiting: "Put up a 'haven't finished moving photos. Quit anyway?'" (`move_in_turn` in
  library_cmds.rs).
- **A card file that is itself broken is copied exactly as it is, and shown as a warning** (2026-09-12, item 106, option b): "Interesting. Sure." The rest of
  the event stays verified and Delete from card still works. @docs/architecture/ingest.md.
- **With "verify after copy" off, an import that finds every file already there is verified and offers Delete from card** (2026-09-12, item 107, option a):
  "Yes, offer it." `import_group_via`, crates/ingest.

## The build and the repo

- **Dev mode is off by default, the dev tools and their rules, the todo store replaces TODO.md, worktrees live in `C:\Users\jw\storylight-wt`**
  (2026-08-29). CONTRIBUTING 1 and 2.
- **sccache is on** (2026-08-29): "No, we will forget to turn it on." The repo's `.cargo/config.toml` sets the rustc wrapper. (Builds now go through the build
  script, CONTRIBUTING 0.)
- **`scripts/build.ps1` stops only the exes built in its own checkout** (2026-08-30, "fix those things"): the app is asked to close its window, and a build
  that finds it still open after 15 s stops and says so instead of killing it.
- **Storylight stays GPLv3-or-later** (2026-08-30): "gplv3 is fine". @docs/SPEC.md section 14.

## The UI

- **Mouse Back steps out one zoom level before it leaves Develop** (2026-08-23): JW asked for this.
- **Develop slider feel** (2026-08-30, relayed by the Code Reviewer, questions 21 to 24): the negative side of Contrast mirrors the positive; positive Dehaze
  uses variant B; the +-100 sliders keep the gamma curve, less steeply; Texture is much stronger. @docs/architecture/pipeline.md.
- **No chat panel in Storylight** (2026-09-12, item 120); **Claude tools cover culling, editing, measuring, probably masking** (2026-09-20, item 174);
  **the command registry** (2026-09-05, "love it. Let's do it"). @docs/SPEC.md section 2 has the dated table.
