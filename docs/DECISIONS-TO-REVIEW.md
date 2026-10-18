# Decisions to review

JW, 2026-08-23: *"Make decisions and list them so I can review later. Better to
make a decision and then rework later."* This is that list. Every session adds
its own entries here, as it makes them, rather than only in commit messages.

Each entry says **who** decided (which session), **what**, **why**, and **how to
reverse it**, so a "no" is a cheap edit rather than an archaeology dig. When JW
has reviewed an entry, delete it, or move what should last into the relevant doc.
This is a queue, not a log.

---

## Decided by a session, for JW to review

- **Awaiting JW (2026-10-11, audit ARC-18, #441): what protects catalog-only user judgment?**
  Flags and edits mirror to XMP sidecars; stack membership, kept stacks, stack names, grid order
  and the undo history live only in the catalog, so a corrupt catalog with no usable backup loses
  them (data.md, "Invariants", now says so). Options: (a) narrow the invariant and rely on the
  rotating backups (what it is today); (b) also mirror stack identity, position and name outside
  the database, for example in the `storylight:` XMP namespace. AI recommendation: (a) now, (b) if
  backups ever prove thin. Reverse: either way is a doc edit plus, for (b), a sidecar writer.

- **The HDR merge as a task (4b), its history entry and its names** (Dev-3, 2026-09-13, #588 WP4;
  the Tech Lead's rulings of the same day). The Merge HDR button sends the command `hdr.merge.run`,
  which answers `{ task }` at once; the merge runs as that task (an Action, on the blocking pool; one
  at a time, a second request is refused), writes `<Base stem>-SL-HDR.dng` next to the sources only
  when it has finished (so a cancelled or failed merge leaves nothing), registers it with the
  collection scan, and puts it in the stack the Base is in. The screen follows the existing task
  facts (`task/progress`, `task/done` whose detail is the file's path, `task/error` with the detail
  `cancelled`), not events of its own; Cancel sends `task.cancel` (one generic command, backed by a
  registry of cancel flags in `tasks.rs`; the merge checks its flag between steps and in its row
  loops). **Never held by the health throttle** (an Action; JW item 36: the user is waiting). The
  merge is ONE library history entry, "HDR merge" (topic `hdr.merge.run`): **undo asks "Are you
  sure? This can't be undone."** (with "Don't show this again") and then deletes the file for good
  (not the Recycle Bin) and forgets its row; **redo makes the merge again from its recipe** (a small
  JSON file in the app's local data, `hdr-recipes\<entry id>.json`, which also tells undo what to
  delete) and redoes the entry when the file is back. If the file was moved out of its collection
  since, undo is a conflict and deletes nothing. **New names, for JW to confirm** (working names,
  item 157): the command ids `hdr.merge.run` and `task.cancel` (and the verb `cancel`, added to the
  list in the id rule); the lane step `hdr.merge.finish` (not a command, like `stack.reset.begin`);
  the task kind `hdr-merge` and label "HDR merge <file>"; the history label "HDR merge"; the setting
  `hdr_confirm_undo` (Settings, under the gear: "Ask before undoing an HDR merge", on by default);
  the request field `confirmed` on `history.undo` and the reply status `confirm` / `working`.
  After a merge the screen offers **Photo | Problems | Compare** (ui/hdr.js): Problems is the merged
  picture with what no frame held (red: too bright in every frame; blue: too dark) and what moved
  (orange: the Base was kept) and what could not be used (yellow) tinted on it, with each colour's share;
  Compare puts the merge beside the camera's own HDR JPG, labelled "Camera's HDR JPG (tone-mapped
  reference, not an input)" (off when the bracket has none). The Problems picture and its shares are
  kept beside the recipe and read with `hdr.merge.get` (a fourth working command id, verb `get`).
  On JW's Estatoe set 9034-36 the overlay marks 0.39% as moved (water and leaves) and 0.01% as clipped.
  Not on main yet: `photo.added` (#559 I1 is unlanded), so the new file is registered by the
  collection scan, which is the same path an import used before #559. Verified on JW's Estatoe Falls
  raws (an `#[ignore]`d test, run by hand): merge, thumbnail of the DNG, one history entry, undo
  with confirmation (file deleted), redo (file made again, entry back). Reverse: delete
  `mutations/hdr.rs`, the two rows and `hdr::FINISH` in `commands/mod.rs`, the confirm/redo branches
  in `mutations/history.rs`, `spawn_job_task` and the cancel registry in `tasks.rs`, the setting and
  its dialog, `Mode`/`Merge HDR` wiring in `ui/hdr.js`.

- **The HDR merge screen's shell, and its names** (Dev-3, 2026-09-13, #588 WP4 step
  4a). "Merge HDR…" sits beside a bracket's HDR badge on the base frame of the
  open stack (shown only when two or more of its frames are raws that can be
  merged) and opens a screen of its own: the bracket's mergeable raws in a column
  on the left, each named by its EV offset from the Base (`−2 EV`, `0`,
  `+2 EV`; darkest first), the picture, and a right sidebar with three tabs
  (Automatic, Eligibility, Contribution; the last two disabled until a merge exists)
  and one Merge HDR button (disabled: the merge is step 4b). Exactly the window, no
  page scroll at 1600x900, 1280x720 and 900x1400 (ui-smoke checks all three); the
  exposures move to a row above the picture below a 1000 px work area, with 10%
  hysteresis. Esc, Back and the mouse's Back leave it for the stack. The layout is
  the prototype's (`docs/design/prototypes/hdr_merge_layout_demo.html`, copied
  here). **New names, for JW to confirm**: the view `hdr` (a view with no header
  tab: `#view-hdr`, `ui/hdr.js`, `hdrOpen`/`hdrClose`) and so the MCP screen name
  `hdr` that `screen_get` reports (the word is the concept's own; "merge" is
  already the stack verb); the words "Merge HDR…" (the entry), "Merge HDR"
  (the button), the tab names, "Exposures", "Base" (all in `HDR_WORDS`, one place);
  `BracketTag.ev` (the frame's metered EV at ISO 100, which the screen needs to
  name a source by its offset). Reverse: delete `ui/hdr.js`, its markup and CSS in
  `ui/index.html`, `hdr` in `views` (`ui/main.js`) and `SCREENS` (`mcp.rs`), the
  button in `bracketBadge` and the `goBack` line (`ui/library.js`), the `ev` field.

- **The app and slcli allocate through mimalloc, not the Windows heap** (Dev-3,
  2026-09-12, #575; decided by the Planner). Why: rawler's CR3 decoder makes
  a separate ~16 KB allocation for every decoded line, from several threads at
  once, and parallel decodes in one process wait on each other in the Windows
  heap. Measured on JW's machine with his CR3s
  (`crates/pipeline/examples/decode_contention.rs`, warm, ms per decode): one
  alone 623 on the Windows heap, 448 on mimalloc; three at once 3853 against
  1799; the same three in three separate processes ~1000 each, which is how the
  heap was found to be the cause (each process has its own). On the SSD
  (E:, JW's library, files not read since boot; 5 opens, median ms, one
  photo alone / the same with two neighbours decoding at the same instant):
  Windows heap 745 / 3826, mimalloc 467 / 761. Through the real pool and
  decoder (`decodes::session_memory`: open, 10 arrows, leave Develop, come
  back), the first open took 3968 ms on the Windows heap and 719–1894 ms
  (median 895) on mimalloc, the re-entry 3513 against 697–723.

  **Memory, and the one setting it needed.** mimalloc keeps freed memory until
  the program allocates again: with its defaults the app held 1.2 GB after
  leaving Develop (Windows heap: 0.1 GB). `configure_allocator` sets
  `arena_purge_mult` to 0 at startup so memory goes back as it is freed. Private
  bytes, MB, over a session: peak 1485 on the Windows heap (2 runs: 1467,
  1485), mimalloc with the setting 1712–1902 (3 runs; 2046 without it);
  after leaving Develop (1 s and 5 s the same) 101–104 against 208–212.
  So mimalloc runs about 250–400 MB higher at the peak, because the decodes
  finish ahead of the arrows instead of during them (all ten arrows opened in
  under 2 ms), and about 100 MB higher at rest. The wanted list's budget (40% of
  available memory, 7.4 GB here) is unaffected. Reverse: delete the
  `#[global_allocator]` lines in `app/src-tauri/src/main.rs` and
  `crates/cli/src/main.rs`, `configure_allocator` and its call in `main`, the
  `mimalloc` and `libmimalloc-sys` dependencies, and the `allocator_tests`
  (`the_app_allocates_through_mimalloc` fails once the app no longer allocates
  through it).

- **The photo being opened decodes with at most the next photo beside it; the
  other neighbours start when it is made** (Dev-3, 2026-09-13, #575; decided by
  the Planner). Why: with mimalloc a cold decode is 467 ms alone and 761 ms with
  two neighbours beside it (SSD, median of 5). Through the real pool and decoder
  on the SSD (5 runs each), opened alone: open 604–618 ms, first arrow 503–574 ms
  (300 ms after the open), second 0. Opened with the next photo beside it
  (chosen): open 743–798 ms, first arrow 0, second 182–299 ms, re-entering
  Develop 514–550 ms (431–466 alone). Before the change: open 719–1894 ms with
  all the neighbours beside it. For JW to judge: the open is about 150 ms slower
  than alone, and the second arrow waits a fraction of a second where the first
  does not. A first attempt also stopped the running neighbours whenever the
  user stepped onto one of them: every later arrow then waited 250 to 440 ms, so
  that happens only for a photo whose decode has not started (a jump). At 1 s
  between arrows, not 300 ms (5 runs, ten arrows each, SSD): open 691–738 ms,
  every arrow 0–1 ms, including the second and third; re-entering Develop
  502–526 ms. So the second arrow only waits for someone who arrows faster than
  about 3 a second. The photo beside the opened one is always the next after it
  in the stack; going back, the first step back after an open waits as the first
  arrow did before (a version that followed the direction of travel was tried
  and measured no better on a walk back, so it was dropped). Reverse:
  set `NEXT_BESIDE_THE_CURRENT` to 0 for the open alone (the tests built with
  `harness` then pass as they are), or delete `State::current_pending`, its use
  in `State::take`, and the stop step at the end of `State::recompute`
  (`app/src-tauri/src/decodes.rs`) to go back to everything beside the open.

- **`ingest_relink` runs off the window thread** (audit-fixer session,
  2026-08-30). It was on the synchronous list for "catalog write, order
  matters", but it now looks up the event's card (a probe of every lettered
  drive, which can stall on a disconnected mapped drive), and the order of two
  relinks of one event is not a real concern: it is a deliberate dialog action.
  Reverse: restore the entry in `app/src-tauri/src/window_thread_commands.rs` and move
  the card probe out of the command.

- **A failed timestamp on a copy is ignored; a failed flush stays fatal**
  (audit-fixer session, 2026-08-30). **DECIDED** (JW, 2026-08-30, relayed by
  the Code Reviewer session; not heard directly by the session that records
  this). JW's words, as relayed: *"If you fail a datestamp, just succeed, no
  warning, no failure."* And on the principle: *"A visible failure DOES beat a
  quietly unverified import. I just don't care about verifying timestamps. Nor
  do I care what byte sequence the file is written to. Nor do I care whether
  the file is encrypted. Some things matter, some don't."* So: the photo's
  content must be written and flushed or the frame fails; its timestamp is not
  checked. Code: `flush_and_stamp` in `crates/ingest/src/lib.rs`. Delete this
  entry once reviewed.
- **Delete from card no longer compares the record's content hash** (same
  session). Why: it is a hash of the card's filenames, so after a partial
  delete it never matches again and the rest could not be finished. The
  per-file copy check replaces it. Reverse: compare it again in
  `ingest_delete_from_card`, at the cost of the stuck half-deleted state.

- **The frame menu says "Move N photos to a new collection…"** (audit-fixer
  session, 2026-08-30; was "New collection from N photos…"). Why: the files
  leave the source folder, with their sidecars; the old wording never said so.
  Reverse: change the label in `ui/library.js` (the `act: "collection"` item).
- **A second move out of a collection that is already being moved from waits
  its turn** (audit-fixer session, 2026-08-30; replaces the earlier "refused,
  not queued"). **DECIDED** (JW, 2026-08-30, relayed by the Code Reviewer
  session): *"why can't we do both?"* Moves out of one source now run one at a
  time in the order asked (a FIFO tokio mutex per source; waiting is an
  `await`, no parked thread). Photos the move before it took are left out and
  the alert says how many. JW, on what happens at exit (2026-08-30, relayed
  by the Code Reviewer session): *"Put up a 'haven't finished moving photos.
  Quit anyway?'"* So closing the window while a move is running or waiting
  asks that question; Yes quits (queued moves are dropped and logged, a
  running one is handled by the Exit drain as before), No stays open. Being
  built. Code: `move_in_turn`, `take_turn` in
  `app/src-tauri/src/library_cmds.rs`. Reverse: refuse it again with a
  try-lock.

- **Decodes the user left behind hold their workers until they end, and an open
  with a colour profile decodes its photo again** (wanted-list session,
  2026-09-06, #533; for the Code Reviewer to rule on). A decode that fell off the
  list gets its flag set, but a decode that began on rawler's mapped read (the
  open photo's own, `State::take`) looks at the flag only once the decompress is
  over: it runs on to the end of rawler's decode, 0.5 to 0.8 s from the internal
  drives and 1.4 to 1.6 s from the card, the read included (section 4, rows 4 and
  E of `docs/design/wanted-list-decodes.md`), and counts against the worker cap
  all that time (`State::running`). A job an open is waiting for does not queue
  behind them: it starts at once on one decode over the cap (`Shared::work`; the
  pool has one thread more than the cap, `DecodePool::start`), so at most the cap
  plus one decodes run at once and never two over it. Only one open can use that
  place at a time: when the user clicks again before the abandoned decode of the
  open before has ended, the newest open waits until one of the running decodes
  ends, whichever is first. What remains is the cost of the stale decodes
  themselves: they hold their workers for the rest of their decompress, so the
  neighbours the list queues wait behind them until they end, and the processor
  time they spend is wasted. The same rule covers an open with a colour profile.
  The pool does not know a photo's remembered profile when `attention/set`
  arrives (the open reads it from the stored edit, a moment later), so the
  position queues a default decode of the open photo and a worker may begin it
  before the open arrives. The open then sets that decode's flag, starts its own
  decode with the profile at once, and the list makes no default decode of that
  photo until the user moves (`State::recompute`, `State::settle`); the stopped
  default decode runs on as above. A photo decoded ahead as a neighbour is
  decoded again when it is opened with its remembered profile, because the store
  holds default decodes only. Reverse, two options, either or both: refuse the
  extra place: in `Shared::work` take only when `st.running < allowed` (drop the
  `Ordering::Equal` arm and `State::take`'s `only_waited` argument) and spawn
  `MOST_WORKERS` threads in `DecodePool::start` again, so an open queues behind
  abandoned decodes as before (the pool tests that pin the extra place, and the
  extra `occupy` lines in the `main.rs` open tests, go with it); and, the
  complete fix for the second decode, give the pool each photo's stored profile,
  so it decodes the neighbours with the profile they will be opened with and
  keys the store by photo and profile.

## JW's own decisions, relayed by sessions (2026-08-23) — recorded (most are built since; an entry that is not says so)

- **Develop slider rulings** (JW, 2026-08-30, relayed by the Code Reviewer session, which numbered the
  questions 21 to 24; not heard directly by the session that records this).
  JW's words, as relayed: *"21. mirror; 22: A and B are fine. I guess B. 24:
  much stronger; 23: keep, though you might change it to like 40% in the first
  three quarters."* Applied as: (21) Contrast below 0 is the mirror of the
  positive side, `k = 1 / (1 - contrast)`, so -100 is `k = 0.5` and a saved
  negative-Contrast edit renders less flat than before (`contrast_exponent` in
  `pipeline_common.wgsl`, #366); (22) positive Dehaze uses variant B,
  `dehaze_relative_veil` (variant A, `dehaze_contrast_led`, stays in the file,
  #364); (23) the +-100 sliders keep the gamma curve but less steeply
  (`CURVE_GAMMA` in `ui/develop.js`, centred rows only, #489). **The reading
  of "like 40% in the first three quarters" is the Code Reviewer's, not JW's:**
  that the stretch which gives +-25 today (the middle HALF of the travel; the
  reviewer first told JW it was the first three quarters, which was wrong)
  should give about +-40, so gamma about 1.32. JW can correct it here; (24) Texture is made much stronger (#489). Reverse:
  each is one constant or one call, named above.

- **How work is sent, in JW's order of preference** (JW, 2026-08-29, relayed
  by render-prep): *"I'm ok with this but my preference is (a) send and forget
  (b) direct message and forget (c) anything resulting in waiting / blocking /
  locking."* (a) is a bus `publish`; (b) a bus `request` to the one receiver
  without waiting, the result arriving later as its own message; (c) is a
  last resort. Also: *"even a messaging bus should seriously avoid locking
  while waiting for a response."* In CONTRIBUTING 6b. Planned, not built
  (TODO #168): grouping will send its request as (b) and everything after it,
  heartbeats included, as (a). Today the UI awaits the `library_scan_progress`
  Tauri command.
  And: *"the objection 'this will take less time if we do not use messaging'
  must be tested thoroughly. Much was done under that flag but turned out
  that wasn't true, messaging is VERY fast and blocking is VERY bad."* In
  CONTRIBUTING 6b: a speed argument against messaging needs measured numbers
  for both ways.
- **Grouping is complete when every photo has an entry** (JW, 2026-08-29).
  JW's first ask: *"create an entry in the db like 'finished_grouping_set' and
  create a hash key… Only set that value once it's complete. That way you can
  still abort and it'll try again next time."* That was built as a folder
  signature in `meta` (reviewer session, render-prep). With the v14 entries
  tree (below), JW chose to **retire the signature**: a grouping scan writes an
  entry for every file it handled, so "every media file has an entry" answers
  the same question, and the marker could never disagree with the tree. An
  abort still retries: entries are written only when a scan finishes. Reverse:
  restore `lib::folder_signature` and the `grouped:` meta row (git history,
  8b3ce10).

- **The catalog is a tree of positioned elements** (JW, 2026-08-29, TODO
  #131/#140): *"all elements of a catalog are first class elements with
  position. They can have children that are first class citizens of that set.
  Acts as tree."* JW leaned to a polymorphic link table over one big node
  table; built as schema v14 `entries` (docs/architecture/data.md), replacing
  `stack_members`. JW's rules and answers, in order:
  - *"if images get put in limbo"* — every photo keeps `collection_id`, and a
    photo with no entry shows at the end of its collection.
  - Regroup from scratch (Reset) clears the order; an unfinished grouping keeps
    it; a finished one keeps it.
  - *"dissolving a stack won't be an issue"* — a dissolved or dragged-out photo
    is a loose entry, so grouping leaves it apart (the reviewer's proposal:
    a photo with **no** entry is "not grouped yet", one with a loose entry was
    placed).
  - Reordering a photo grouping hasn't handled yet: *"I would keep the order
    info in the UI until you're done. Losing a position or three isn't as big a
    deal as having to create entries we aren't ready for."* No entry is made
    early.
  - A stack made from the partial results of a running scan **takes in the rest
    of its cluster** when the scan finishes (JW picked this over keeping the
    leftovers as a separate stack). Stacks from before the scan never grow.
  Agents' choices, not JW's: undoing a stack made before grouping had its
  photos returns them to no entry, so they're grouped (reviewer); once a
  mid-scan stack has grown, undoing it reports "changed since", like undo after
  a regroup; the scan gives an entry to every file it listed at its start,
  including one it couldn't read, and to none that arrived mid-scan; the v14
  migration gives unstacked photos no entry, so they're grouped once more after
  the upgrade (separated singles may cluster that one time). Where the old table had a photo in two stacks, the migration keeps it in the kept stack over a draft, else the newest stack; it counts the dropped duplicates in `meta` (`v14_dropped_memberships`) and removes stacks left empty. Reverse: the
  migration copies `stack_members` into `entries`; going back means a v15 that
  does the opposite.

- **The grid's order after a reorder** (agents, review of 47e99c8/e7dcb26; JW's
  rule "new stacks get appended", 2026-08-22, applied to stacks the *scan* finds).
  A stack the *user* makes, and photos they dissolve or drag out, keep the place
  where it happened instead of going to the end: a new stack takes the earliest
  place its photos had, loosened photos take their stack's place (one apart, in
  the stack's order). A drop on the spot it came from records nothing. Reverse:
  `set_members`/`loosen_stack` hints in crates/catalog/src/lib.rs.

- **Import is an action, not a chore** (JW, relayed by the docs session): *"If I
  ask for an import, it's user-initiated. Better do it slowly but not as a
  chore."* So import is never held at red, but it is **paced** (it slows down)
  while its resource is red or orange. The general rule: user-initiated means
  action, but a heavy action still gives up its *speed*, not its turn, under
  pressure. **Built by mcp-lhf:** import runs as `Class::Action` and pauses
  between files, 200 ms at orange and 500 ms at red (`tasks::pace_for`). The
  numbers are mcp-lhf's choice. "Pressure" is the worse of CPU and memory, not
  the disk score, because the disk score is free space only and pausing can't
  help a full disk (ui-lhf's review). Reverse or tune: `pace_for` / `pace` in
  tasks.rs. Not yet in README's four principles; that wording is JW's to approve.
- **A nearly-full disk stops disk work, and the banner says so** (JW: *"a full
  disk stops tasks: I'm fine with this. We can use the same banner created
  today to say 'Disk is nearly full, can't continue'"*). The disk's health
  score is free space only (`score_storage`, crates/metrics/src/lib.rs: the better of
  a ramp on the free share, 3% to 15%, and one on the free GiB, 10 to 100), and the
  stop is the red band, below 0.7 of 4: free space under about 5% AND under about
  26 GiB, whichever is more generous (3% and 10 GiB is where the score reaches 0,
  not where the stop begins). It holds every chore that writes the catalog or the disk's
  caches, and
  clears only when the score is back at 1.0 (`DISK_FULL_CLEARS_AT`, tasks.rs): about 6%
  or 32 GiB free. The numbers follow `score_storage`, so they move when its knees are
  refit. Built by mcp-lhf. **Which chores (Tech Lead ruling, 2026-10-11, #382):** the ones whose spec says
  `writes_disk` (grouping, the raw check, EXIF, the tags index, the library walk, drawing pictures,
  and the work queue's per-photo passes). The flag is on the task, not a second resource: the disk's
  busyness is another thing from its being full. A held chore is counted as a catalog-write waiter,
  which is what raises the banner; an action is never held (import on a full disk is #424).
  **mcp-lhf's choice:** the disk message appears as soon as disk work is
  waiting, not after 15 minutes like the other message, because a full disk
  won't recover by waiting. Reverse: in `RedClock::notice` (tasks.rs), require
  the same 15 minutes for `DiskFull`. Longer term the disk score could also
  measure load (queue depth / active time), not only free space.
- **Chores never run at red, with no time limit; a banner appears after 15 min
  of red** (relayed by the throttle-at-red work, merged in 19415dc).

## 2026-08-23 — Develop/zoom session ("ui-lhf")

### Zoom (the easel and its context)

- **Max zoom depth is 3 levels (2×, 4×, 8×).** Why: the working image is
  half-resolution, so past 8× there is nothing more to see until #146 step 2.
  Reverse: `ZOOM_MAX_DEPTH` in `ui/develop.js`.
- **Context panes have a 6 px gap and the outline is a 1.5 px white border.**
  Why: smallest that reads on a 4K display. Reverse: `ZOOM_GAP_PX`, and
  `zoom_outline` in `display.wgsl`.
- **Size labels sit in a band under each pane, not over the photo.** Why: never
  hide picture to show a number. Costs ~1 line of height per pane. Reverse:
  draw the band inside the picture rect in `Viewport::render`.
- **Size labels are drawn by the display shader with a built-in 5×7 pixel font
  (digits, ×, space only).** Why: the photo is a native window, so no HTML can sit
  on it, and a real text renderer is a lot of machinery for twelve glyphs.
  Reverse: a glyph atlas, if labels ever need letters.
- **Mouse Back steps out one zoom level before it leaves Develop.** JW asked for
  this. One detail was mine: Back only leaves Develop once you are unzoomed.
- **The unzoomed easel shows no size label.** Why: the Info card already shows the
  photo's size. Reverse: give the single pane a label in `zoomPanes()`.

### Opening photos and colour profiles

- **A photo opens without waiting for the Adobe profile scan**, unless the photo
  is set to a specific Adobe profile. The dropdown fills in when the scan
  finishes. Why: principle 4, an action never waits on a chore. It cost 8.8 s
  this morning.
- **The profile index is cached at `%LOCALAPPDATA%\Storylight\dcp-index.tsv`.**
  Why: 1.65 s to 20 s per launch becomes 0.05 s. Reverse: delete the file and the
  scan simply runs in full again.

### Technical card (Info tab)

- **It is read live from the raw's header, not from the catalog.** Why: it shows
  more than the index stores, and it takes milliseconds. Cost: none for an offline
  drive, since Develop cannot open those either. **Raws only**: a JPEG gets no card.
- **Wording:** "Exp. comp.", "White bal.", metering code 5 shows as "Evaluative"
  (Canon's word, since you shoot Canon), a subject distance of 0 is hidden, and
  shutter shows as "1/200 s".
- **The order is your default, and it is ALSO editable in Settings → Develop
  (↑/↓, Reset).** That control was built before you said "config later". It is
  merged and harmless, but **say "remove it" and it goes**: delete the Settings
  section and `renderTechOrderEditor`.
- **The order is stored in this machine's WebView storage, not the catalog.**
  Why: no Rust change needed. Cost: it doesn't travel with the library. Reverse:
  two Rust commands storing it in catalog `meta`, as the keymap does.

### Cleanups and process

- **While another session's Rust build ran, I took only front-end work** (one
  cargo at a time, after the morning's lockups). I skipped #111 (label UI), #115
  (merge animation), #114 (import pacing) and #137/#138 (re-skin) as needing your
  eye or taste.
- **TODO #101: I changed only the three folder-name fallbacks.** I left the
  RAW/IMG extension lists in `slcli` and in two examples and a test, because those
  crates do not depend on `storylight-ingest`, and adding a dependency to share a
  list is not worth it. Reverse: add the dependency and use `is_media_path`.
- **The ui-smoke test stub now gives the page an in-memory `localStorage`**, so
  code that remembers preferences runs in tests instead of being stubbed around.
- **A worktree's Rust can be checked against the main checkout's build cache
  while your app is closed** (`CARGO_TARGET_DIR=<main>/target`, `-j 2`). Why:
  a fresh worktree has no cache, so a cold build (13 min at full speed, much
  longer at `-j 2`) means a second ~70 GB `target/`, and copying caches is what
  locked up your machine this morning. The cost is that main's cache briefly
  holds the branch's build, so main is rebuilt from `main` straight after the
  merge, as it was here (`d854796`, 53 s). Only safe while the app is closed,
  because a running app locks the exe in that cache. Reverse: CONTRIBUTING §1's
  cold worktree build.
- **Overlays over Develop are tracked by name** (`suspendViewportForOverlay(on,
  name)`), so closing one of two open overlays doesn't bring the photo back over
  the other.

## 2026-08-23 - MCP session ("mcp-lhf", was "mcp-relay")

- **The loupe (#162) is a separate MCP tool, `get_crop`, not a crop mode on
  `get_sheet`.** Why: one frame, one purpose, its own small argument list
  (filename, x, y, size), and contact-sheet calls stay simple. It crops the
  camera's full-size embedded JPEG (about a second), not a raw decode, so it shows
  in-camera sharpening; good enough to confirm focus. Reverse: fold `get_crop`
  into `get_sheet` as a `crop` argument (mcp.rs + tools.json), or switch the
  source to a raw decode in `preview_crop_jpeg` (crates/ingest).
- **Image-decoding MCP tools run one at a time across all Claude sessions**
  (sheet_get, crop_get, stack_rank_get, frame_metrics_get, frame_analysis_get, frame_render,
  histogram_get and the eyedropper and hue reads; the list is `is_heavy` in mcp.rs).
  Catalog-only tools stay concurrent. Why: since the pipe now serves several
  sessions at once (bc8b676), two sessions decoding full-size frames together
  would crowd your machine (principle 2). Before the multi-client fix they were
  serialized by accident. Reverse: delete the `HEAVY` mutex in `respond`
  (mcp.rs), or make it a semaphore of 2.
- **`list_collections` counts only a folder's own photos, not its subfolders'.**
  So "2025" shows the loose photos in that folder, and "Aruba" shows its own.
  Why: that matches what `list_frames` lists for the same id. Reverse: drop
  the `instr(...)= 0` clause in `photo_summary_in` (catalog).
- **A photo you set to a named colour profile still waits for the profile
  index on a cold scan** (decided with ui-lhf, 2026-08-23). The alternative
  (render with the camera's own profile, then switch when the list lands) was
  built and then dropped: it would show a photo you deliberately set to a
  profile in the wrong colours for a moment, against the README's fidelity
  floor. The wait is rare now: the index is cached (dcp-index.tsv), so it only
  happens on the very first launch or right after a Lightroom update changes
  profiles (~20 s then, 0.05 s otherwise). Reverse: show the camera's embedded
  preview until the list lands (`for_camera_if_ready` + `profiles_pending`),
  so nothing wrong-coloured is ever drawn.

## 2026-08-23 — Full-resolution zoom session ("zoomres")

JW: Develop zoomed in "looks terrible. fix plz" (a sharp R5 frame looked soft at
the deepest zoom). Built TODO #146 step 2. All of these are zoomres's choices.

- **Malvar-He-Cutler for the full-resolution window, not RCD.** Why: one
  compute pass, 5×5 linear kernels, no intermediate textures, and clearly
  sharper than bilinear; RCD is several passes and a bigger job. #76 (RCD)
  stays open as the quality upgrade. Reverse: `demosaic_full_cs` in
  demosaic.wgsl and its mirror `demosaic_window` in lib.rs's tests.
  **Superseded 2026-10-04 (#76, #711): RCD is built, on by default, behind three
  Settings > Image quality boxes (JW's call after the quality gate: 10-17% less false colour, no
  maze at high ISO, 3-6% softer, fixed by a matched sharpening).** Malvar-He-Cutler stays the other
  choice. docs/architecture/pipeline.md has the two demosaics. **The matched sharpening is off
  (2026-10-10, Tech Lead, board 900): the 3-6% softness was measured on the demosaic alone, before the colour matrix and tone
  curve; through the real pipeline (board 874) RCD is not softer (sharp 0.99-1.02), and 0.5 over-sharpened.**
- **Full resolution takes over as soon as a pane enlarges the working image
  (magnification > 1), not only at "1:1".** Why: any enlargement of the
  half-res image is where softness starts. Reverse: the `magnification > 1.0`
  test in `Viewport::render`.
- **The Bayer plane stays on the GPU for every open Bayer raw (~93 MB VRAM),
  not only once zoomed.** Why: zooming in then needs no re-decode or
  re-upload; the alternative is keeping it on the CPU side and uploading on
  first zoom (~100 ms). X-Trans, four-colour and monochrome raws don't keep it
  and get no full-resolution zoom (Malvar-He-Cutler is Bayer-only; reviewer's
  969ecaa #5). Their half-res working image assumes a Bayer quad too, so they
  are wrong at every zoom; not fixed here. Reverse: `ImagePlane::sensor`,
  `is_bayer_2x2`.
- **The window reaches 12.5% past the visible area on each side, is capped at
  24 MP (~192 MB), and is rebuilt smaller on each zoom in.** Why: a rebuild is
  one compute dispatch, so a small margin costs little time and saves memory.
  Its size follows the easel: on a 45 MP R5 and a large easel it can reach the
  cap just past 1:1, then about a quarter of that per level deeper (~48 MB,
  then ~12 MB). Near the cap the margin shrinks to fit, down to 3%; below that
  the pane shows the working image (it is close to 1:1 there anyway), because
  a window with no room to pan would be rebuilt every frame. The old window is
  dropped and retired with a non-blocking poll before a new one is allocated
  (usually freed by then; not a blocking wait, which would stall the render
  thread). A refused allocation falls back to the working image instead of
  crashing, and that size is not retried for the image (reviewer's 969ecaa
  #2/#3 and zoomfix #1-#3). Reverse: `DETAIL_MARGIN`, `DETAIL_MIN_MARGIN`,
  `DETAIL_MAX_PX`, `reuse_window`, `detail_refused`.
- **Max zoom stays at 8× (ui-lhf's entry above), but its "why" has changed:**
  8× of the half-res image is 4× of the sensor, so each photosite is now 4×4
  screen pixels of real data rather than a stretched average. Whether to go
  deeper is JW's call.
- **Sharpening and noise reduction default to Lightroom's raw settings:
  Sharpening 40 (Radius 1, Masking 0), Luminance 0, Color 25.** Why: all 3,000
  of JW's sidecars scanned carry exactly these. A JPEG/TIFF/PNG gets 0 for
  both. Reverse:
  `DEFAULT_RAW_SHARPEN` / `DEFAULT_RAW_COLOR_NR` (main.rs) and their develop.js
  twins.
- **They are matched to Lightroom by measurement, on one frame.** Against JW's
  full-size Lightroom export of `_T1A8902` (R5, ISO 800): edge crispness,
  grain and colour speckle within about 6%. That needed sharpening 5.5 times
  Lightroom's number (`SHARPEN_GAIN`) and the full colour average at 25
  (`COLOR_NR_MIX`). One frame only; TODO #78 has the re-check on others.
- **Sharpening changes encoded brightness only**, after the display encode,
  the same amount on each channel. Why: sharpening each channel (or linear
  brightness) also sharpened colour noise (speckle 0.0054 vs Lightroom's
  0.0033); this matches Lightroom's 0.0033. Reverse: the `sharpen` lines after
  `display_encode` in display.wgsl.
- **Noise reduction is a pass over what the display shows**: the
  full-resolution window and a denoised copy of the working image, so it
  applies at every zoom and to JPEGs and non-Bayer raws too (review of
  0fbd733 #1, #3). Cost: up to ~2 × 192 MB for the window and ~125 MB for the
  working copy on an R5, while noise reduction is on (Color 25 is the raw
  default, so usually). Reverse: drop `ensure_denoised` (and lose noise
  reduction below the window).
- **Every photo's sharpening looks different from before 2026-08-29,
  including edits you saved.** An untouched raw went from our old 25 to
  Lightroom's 40, and every Amount now passes through `SHARPEN_GAIN` (5.5),
  about 8.8 times the old strength at the default. Deliberate: the old
  numbers didn't mean what Lightroom's do. Calibrated at 1:1 on one frame;
  fit view is uncalibrated. Reverse: no migration exists; an edit can be
  reset to its defaults.
- **Sharpening has a soft limit** (±2 stops, easing in from about one) in
  place of a hard clamp at ×0.5..×2, so Amounts above ~70 keep getting
  stronger instead of pinning into hard halos. Reverse: `sharpen_ratio`'s
  last two lines.
- **Masking judges edges on Exposure + a 2.2 gamma, not the full display
  encode** (reviewer's b9ad280 #5). Why: JW asked that shadow grain not count
  as edges, which needs brightness as seen; the default look's curve and the
  tone sliders would cost a full grade per tap (eight per pixel) for a small
  change in where the threshold falls. This does make Masking depend on
  Exposure again, deliberately, unlike 626776a. Reverse: `sharpen_ratio`'s
  `enc` in display.wgsl.

## 2026-08-23 - image-load session ("finish165", was "load-fix")

JW asked to "finish 165". These are my calls.

- **The sharpness cache's spelling is unified, without re-decoding anything.**
  This was listed as your call, because the obvious fix re-decodes every
  collection once. Instead, the new per-frame record is keyed by canonical
  path, and a frame missing from it first reads the old sharpness cache under
  both spellings. Frames already scored keep their scores, and nothing is
  decoded again. Reverse: drop `old_sharpness` in `crates/library/src/analysis.rs`
  (frames then re-measure once as they're next seen).
- **The grouping scan still decodes for the thumbnail alone.** Measuring
  everything in that same decode would leave less work in total, but each cold
  frame would take 884 ms instead of 443 ms (CR3, release build), and the
  stacks are what you wait for when you open a never-seen folder. So the scan
  stays fast, and sharpness and stats share one decode afterwards (two decodes
  per cold frame, not three). Imported folders get the full measure right after
  the import, so opening them only reads. Reverse: in `cached_signature`
  (crates/library/src/lib.rs), call `analysis::measure` with everything.
- **Sharpness and stats wait for the grouping scan to reply** before starting
  (`afterGrouping` in ui/library.js). The winner covers and trophies appear a
  little later on a first open, after the stacks. Reverse: call `afterGrouping`
  at the top of `enterCollection`.
- **After an import, a chore measures the new folder** (sharpness, stats, rank
  inputs, thumbnails) while its bytes are still in the OS cache. It's a chore,
  so it waits at red, and the import itself is finished before it starts.
  Reverse: delete the spawn at the end of `ingest_import` (ingest_cmds.rs).
- **`open_image` runs its decode off the main thread, and its GPU half on the
  render thread** (resolved: since the render thread, c6e3b72 and e0648f6, TODO
  #166(a), every viewport command is a message to the one thread that owns the
  Develop viewport; see the 2026-08-29 entry below and CONTRIBUTING §6b). The
  older note here said the GPU half still ran on the window thread; it no longer
  does.
- **The event-edit commands (merge, unmerge, split, forget) run async under one
  lock.** They rescan the card, which is too slow for the main thread. The lock
  keeps two quick edits from interleaving, which the main thread used to
  prevent by running one at a time. Reverse: `EVENT_EDITS` in ingest_cmds.rs.
- **Left on purpose:** `photo_shot_info` still reads the file's header (it
  shows metering, flash, white balance and more, which the EXIF pass doesn't
  store; it is already off the main thread). The import screen's card
  thumbnails are still not reused (the post-import pass makes the library's
  own).
- **Leaving a collection before its grouping scan has started doesn't start
  it.** If you leave while its stored stacks are still loading, that visit
  starts no scan and no chores; your next visit runs them, in order. A scan
  that has already started still carries on in the background, as your
  async rule says. Why: starting it anyway ran a full-priority scan of a
  collection you'd left ahead of the one you were looking at, held every
  analysis chore behind it, and could race a second scan of the same folder
  if you came back (reviewer, 57f7e51 #1/#2). Reverse: in `enterCollection`
  (ui/library.js), carry on after `library_open` even when `!here()`, but then
  the scan needs a low-priority mode and a per-folder dedupe in the backend.
- **Two known limits left in the decode-ahead cache** (reviewer, 57f7e51
  #5/#6): a decoder that *hangs* (rather than crashing) still hangs the open
  that retries it after the 10 s wait; and a decode-ahead overtaken by leaving
  Develop isn't kept, so returning to that exact frame within a second or two
  decodes it again. Both are rare and cost time, not correctness; the render
  thread does not own decodes, so a decode owner with a limit of one or two raw
  decodes at once is still open (TODO #166's "decode side"). Reverse: n/a. (Since #533
  the decodes belong to the wanted list's workers, decodes.rs: the 10 s wait and
  the retry are gone, an open waits for its own photo's decode; a decode that
  hangs still holds that open.)

## 2026-08-29 - default render (render-prep), JW: Develop is "dull and darker" than Lightroom

- **Every raw now opens with Lightroom's default look, measured from your
  export.** Adobe Standard is the default profile when it's installed, and the
  display ends with a tone curve fitted to your Lightroom export of
  `_T1A8902` (mids about a stop brighter, highlights rolled off, sRGB). This
  changes how every raw looks by default, toward what Lightroom shows. A photo
  where "Camera neutral" was picked by name keeps the camera matrix, and your
  sliders still work underneath it. Why fitted, not Adobe's published default
  curve: that one measured further from your Lightroom (it clips the
  highlights Lightroom keeps). Reverse: in `display_encode`
  (pipeline_common.wgsl) drop the `base_tone` step, and set
  `color::DEFAULT_PROFILE` aside in `decode_raw`.
- **A DCP's two calibrations (tungsten, daylight) are blended for the shot's
  light**, as the DNG spec does (matrices and hue/saturation maps, linear in
  mireds). The app used to take the first, tungsten, for every shot. Reverse:
  `ColorProfile::from_dcp_for_light` calling `from_dcp(d, 0)`.
- **"Camera neutral" keeps the default look.** It has no tone curve of its own,
  like Adobe Standard, and Lightroom gives any curve-less profile its default
  tone. Profiles that carry their own curve (Camera Standard, Landscape...) get
  only that curve. Reverse: `gets_base_look` in crates/pipeline/src/lib.rs.
- **The default profile never waits for the profile index.** Before the
  startup scan finishes, the camera's Adobe Standard is read straight from
  where Adobe installs it; if that fails, the photo shows with the camera's
  matrix and that decode isn't cached, so the next open picks up Adobe
  Standard. (The reviewer: a cold start can take ~70 s; UX first.) Reverse:
  `dcp::adobe_standard_direct` in `decode_raw`.

## 2026-08-29 - grouping becomes a real message, send and forget (render-prep)

JW: "is that using messaging?" (of the grouping-complete marker), then "do
adversarial pros and cons and make a decision, but don't consider how much
work it is", then, correcting my first design: "no replies. Send and forget.
Later you may get a response."

- **Decided, not built (2026-09-12: the UI still awaits `library_scan_progress`): grouping is driven by messages, never awaited** (a direct message for the request, broadcasts for everything after it, per JW's order of preference above)
  (TODO #168): the UI sends `grouping/ensure` as a bus request (not awaited); one owner per folder does
  the work and later publishes progress, partials and `grouping/done`. For:
  one owner per folder makes duplicate scans impossible by construction (the
  race the reviewer found in 57f7e51); the marker's rules live in the one
  owner every path goes through; `grouping/done` makes a skipped or finished
  grouping visible to the stack view, MCP and the chores, which start on it;
  it is the messaging JW asked for; the owner is testable without the app; the
  job no longer belongs to the screen that asked. Against, and how each is
  met: a lost message could leave the screen waiting (a heartbeat at least every 2 s per job; after 10 s of silence the screen logs the timeout, checks the task registry directly, and re-publishes if the job is gone; JW asked for exactly this; and re-entering publishes
  `grouping/ensure` again, which merges or re-sends `grouping/done`); two
  grouping paths during a transition (`library_scan_progress` is deleted in
  the same change); progress is keyed by folder, not by visit, so a visit that returns mid-job hears the running job (a per-visit id stranded it; reviewer);
  a reset arriving mid-job (queued behind it, per folder, in arrival order);
  zoom-ui is rewriting the same code (built after wt/stackorder). My first
  version used request/reply with an awaited reply; JW rejected that.
  Reverse: keep `library_scan_progress` as the only grouping path and close
  #168.

## 2026-08-29 - the render thread (TODO #166(a), render-prep)

- **A photo that crashes the render thread twice in 30 s is not reopened a
  third time.** After a crash the viewport is rebuilt and the photo reopened
  once; if the same photo crashes it again within 30 s, Develop shows
  "Couldn't display this photo." and logs an error, instead of looping
  (rebuilding the GPU device each time). Proposed by the reviewer; the 30 s and
  the wording are mine. Reverse: a different gap, or a visible notice on the
  first rebuild too.
- **The GPU viewport is created when the app starts, on the render thread**,
  not on the first visit to Develop. It takes about 1 s of a background
  thread at startup; in exchange the first visit to Develop doesn't wait for
  it. Reverse: create it on the first visit (still on the render thread).

## 2026-08-29 - import fixes (render-prep, for JW via the reviewer)

- **An import that didn't finish shows "This import didn't finish…" with
  Finish import, and no Delete from card.** Finish import runs the normal
  import into the same folder: files already there with the same bytes are
  skipped, missing or bad ones are copied, every file is checked. It is the
  way to get Roadside Flowers verified. Delete from card stays hidden until
  then (it refused anyway). Reverse: a different wording, or a separate
  "check only" action.
- **An import is recorded as started (not verified) before it copies**, so
  one that dies part-way shows as unfinished instead of never imported.
- **Questions before a destructive step use a real OK/Cancel dialog with
  named buttons** ("Delete from card" / "Keep them", "Recycle" / "Keep"),
  and anything going wrong answers Cancel. Reverse: different labels.

## 2026-08-29 - the Analysis view and blown area (analysis builder, for JW)

- **DECIDED by JW (2026-08-29: "it should count toward the score, obv."): blown
  area counts.** `issues_of` adds a "blown" issue (the worse of two rubrics, the
  largest region and the total share) so it can lower acceptability, which
  `render_frames`' `min_score` checks; and `rank_parts` caps the exposure
  sub-score at the blown score on the same 0..1 scale (`min`, never raises, no
  weights; the existing exposure term only sees 1% of hi-clip in a 320 px
  thumbnail). A frame whose record lacks the measurement is not penalised until
  it is measured. Note the designed (unbuilt) auto-reject of an F frame in
  docs/design/best-of-stack.md: a blown F must not auto-reject a frame, so if
  that is ever built it needs to look at the "soft" issue only. Reverse: drop
  the `issues_of` block and the `rank_parts` cap.
- **Rubrics** (`crates/library/src/rubric`): a rubric takes a `Quantity` (value +
  unit) and returns a `Score` 0..4; no measurement inside, no scoring inside
  measurement; a wrong unit gives `None`, never a conversion; no weights. The
  presenter's grades all come from rubrics. Migrated, each with the old function
  copied into a test module and proven bit-identical over a sweep and at every
  edge: the sharpness buckets, `sharp_subscore` (now `SharpnessRamp`),
  `tone_of` (measurement `tone::measure` returns the raw numbers; `rubric::tone`
  holds the exposure, contrast and colour formulas), and the MCP `grade()` (now
  `Score::letter`). ~~The analysis record still stores the scored tone
  sub-scores, so `ANALYSIS_VERSION` is unchanged; the price is that changing a
  tone rubric later needs a bump (a re-decode of every frame). Storing the raw
  `ToneMeasure` instead would let a rubric change take effect on read, at the
  cost of one bump now.~~ (Superseded 2026-08-30, "tone measurements stored":
  the record stores the measurement and the sub-scores are judged on every
  read, so a rubric change needs no re-decode.) Not rubrics, left on purpose: `tags_from_stats` (categorical search
  tags, not 0-4 scores), the wording bands in `issues_of` (text keyed on a score),
  the rank weights, the weakest-link minimum and neutral fallbacks in
  `rank_parts` (aggregation, no weights added), `metrics::Score::band` and
  `ui/score.js` (colours: a continuous ramp anchored at 0, 1, 2, 3 and 4.3, the continuous
  form of `Score::band`),
  and `metrics::Score::grade`, ~~which rounds to the nearest whole point and so
  disagrees with `Score::letter` for 0.5 to 0.7 (D against F), which changing
  would alter its behaviour~~ (since 2026-08-30, "one grade letter": it reads the
  letter from `crates/grade`, so the two agree).
- **Blown means luma >= 251**, the line `clip_high` already uses, not "any
  channel": a saturated red or blue has a low luma and is not blown white.
  Near-white is luma >= 235. Reverse: a per-channel definition (per-channel
  clipping is on the candidate list, TODO #170).
- **The blown grade curve is a first pass, not fitted:** largest region 4 at
  <= 0.1% of the frame and 0 at >= 5%; blown pixels 4 at <= 0.2% and 0 at
  >= 10%, log scale between. Reverse: label some frames and fit it.
- **Blown area is measured on the camera's embedded preview, not the raw**, and
  says so in every row's tooltip. A preview is tone-mapped, so blown in the
  preview is not always unrecoverable in the raw (raw clipping: built
  2026-08-30, "blown area from the raw" below; the raw is used when present).
- **Stored in the existing record, no `ANALYSIS_VERSION` bump,** and asked for by
  the standard chores (quality/rank, stats, post-import), so a frame measured
  before this is decoded once more when a chore first reaches it (cost: see the
  blown-area numbers below). Nothing runs at startup. Reverse: make only the
  Analysis view ask for it.
- **The Analysis view's photo is a 1024 px thumbnail**, which is a second
  thumbnail size (320 px is the grid's), so the first view of a frame costs one
  more decode for the 1024 px JPEG. Reverse: show the 320 px one, scaled up.
- **Stepping with the arrow keys in Analysis moves Develop's context** (the same
  stack and index) without opening the frame in the GPU viewport; Develop opens
  it when you go back. Reverse: keep a separate index for Analysis.

### Blown area: the real numbers and the thresholds (2026-08-29)

Measured with `cargo run --release --example blown_probe` on all 1797 frames of
Witchy Photo Shoot with Jo (the camera's embedded preview, 512 px stats image):

| Frame | what it is | blown % | largest patch % | near-white % |
|---|---|---|---|---|
| _T1A9103 | dappled sun on the dress | 0.81 | 0.315 | 2.10 |
| _T1A9133 | dappled sun on the dress | 0.20 | 0.086 | 1.78 |
| _T1A9283 | dappled sun on the dress | 0.50 | 0.035 | 2.10 |
| _T1A9553 | dappled sun on the dress | 0.16 | 0.031 | 0.90 |
| _T1A0031 | shaded cauldron (should be clean) | 0.92 | 0.156 | 3.20 |
| _T1A9913 | shaded cauldron (should be clean) | 0.26 | 0.060 | 1.55 |

Whole shoot: blown % median 0.65, p90 1.77, p95 2.07, p99 3.68, max 7.05; largest
patch % median 0.107, p90 0.347, p95 0.456, p99 0.685, max 4.5 (241 frames over
0.3%, 60 over 0.5%, 8 over 1%).

**The measure does not separate the dappled dress frames from the shaded ones.**
The cauldron frame _T1A0031 has more blown area (0.92%, largest 0.156%) than
three of the four dress frames, because it has sky showing through the trees.
Only _T1A9103 stands out (largest patch 0.315%). Thresholds that keep both
cauldron frames an A (largest patch good end 0.25%, total share good end 2%)
penalise only _T1A9103 of the four (largest-patch score 3.6, a B), and the
other three dress frames score 4. To catch those, the number is not enough:
the patches on the dress are small and under the clip in the preview, so it
would take a measure of the dress area itself (needs a subject), the raw's
clipping, or a per-channel/local measure (TODO #170). Chosen thresholds:
largest region 4 at <= 0.25% of the frame, 0 at >= 2.5%; total blown share
4 at <= 2%, 0 at >= 10%; log scale between. About 16% of this shoot's frames
(those over 0.25%) get some penalty; the worst, 4.5%, is an F.

**Cost.** Per frame on this machine (release): decode of the embedded preview
251 ms, resize to the 512 px stats image 322 ms (shared with the stats pass,
which makes it anyway), and the blown measure itself 1.2 ms. So a chore that
already decodes a frame pays +1.2 ms for it. A frame whose record lacks the
field needs the decode again: about 0.57 s of CPU each (decode + resize), so a
first pass over an 1800-frame collection is about 17 minutes of CPU, about
9 minutes at two chore threads (not measured, estimated), done once, in the
background, paused during grouping scans, when the collection is first opened
after this change. Nothing runs at startup.

## 2026-08-29 - person detection trial (persontrial session, for JW)

**JW ruled 2026-08-29: adopted (RT-DETR + YuNet), built in the next entry.**
Still open from this list: how a release ships the models (todo #175).

AI recommendations from the trial in @docs/design/person-detection-trial.md
(55 real frames):

- **Adopt RT-DETRv2 r18 (Apache-2.0) at 640 for "where is the person"**, and
  **YuNet (MIT) at 640 for faces and eye positions**, both **on the CPU**.
  RT-DETR found Em in 29 of 30 Witchy frames, YuNet 24 of 28 visible faces;
  no detector put a box on the 5 flower frames. Why CPU: in a real pass
  (decode, then detect) DirectML was no faster for RT-DETR (~140-160 ms
  either way), slower for YOLO, and only ~3 ms faster for YuNet, while
  sharing the GPU with Develop. Reverse: `Want::Gpu` in
  `crates/vision/src/provider.rs` is already the GPU path.
- **Not YOLO11n as the main detector** (AGPL-3.0, missed 2 subject frames
  RT-DETR found, partly CPU under DirectML). Reverse: it is wired and tested
  in the same crate; pick it if speed matters more than recall (25 ms CPU).
- **A tiled YuNet pass (1280 px, 6 tiles) only when a person is found but no
  face**, keeping a tile-only face at >= 0.8. Recovered 2 of 4 missed faces
  here with no false ones; fitted on the same frames, so tentative.
- ~~**The crate stays out of the default build** (`default-members` in
  Cargo.toml) and nothing depends on it, because it downloads and statically
  links ONNX Runtime (31 MB download, 9.4 min cold build of the crate).
  Reverse: add it to `default-members` / as a dependency when a feature uses it.~~
  (Superseded: `crates/vision` is now a workspace member in the default build and
  a dependency of `storylight-library`. The build-cost figures above still hold.)
- **Models are downloaded, not committed**: `crates/vision/fetch-models.ps1`
  checks each sha256 from @crates/vision/MODELS.md into the gitignored
  `models/`. How the app gets them (bundled vs first-use download) is still
  JW's call.

## 2026-08-29 - people and faces in analysis (subjects session, for JW)

**JW's ruling (2026-08-29):** adopt the trial's recommendation: RT-DETRv2 r18
(people) and YuNet (faces) on the CPU, inside the existing analysis decode,
stored as an optional field without an `ANALYSIS_VERSION` bump, recorded with
the models that produced it; face and subject problems are named issues that
count toward acceptability and may cap the rank's exposure like blown; no
weights; no penalty for unmeasured or nobody. Not YOLO. Built as
@crates/library/src/subjects.rs + `rubric/{subject,face}.rs`; described in
@docs/app.md (Analysis). Calls made by the subjects session, each with what
would reverse it:

- **Person threshold 0.4, and 0.6 for a box under 1% of the frame.** Over all
  1797 Witchy frames (run at 0.3 to see the band), the best person in the
  0.30-0.45 band was nearly always Em in dark clothes against dark woods
  (checked by eye on 12 frames: 9 real); the false ones were small boxes on a
  prop in her hand (a spoon 0.32 at 0.7% of the frame, the stirring stick 0.46
  at 0.24%). Gertrude's best person was never under 0.64. Reverse: a shoot
  where small real people (a far crowd) matter; lower `SMALL_PERSON_THRESHOLD`.
- **The judged face is the largest with confidence >= 0.75 and height >= 4%
  of the frame**, not simply the largest: on `_T1A0229` the largest "face"
  was YuNet on a hand (0.67). Cost: a real but unsure face (`_T1A9853`, 0.60,
  under a brim) is shown, not graded.
- **Thresholds** (each in the rubric's doc comment with its percentile):
  face brightness 4 from 55 to 215 of 255, 0 at 25 / 245; **the dark end is
  deliberately low so a well-exposed dark skin tone is never "too dark"**
  (being too dark for the setting is the against-the-rest rubric's job);
  face against the rest of the frame 4 down to -1.5 stops, 0 at -3.5; left vs
  right 4 to 1.5 stops, 0 at 3.0; light spread (8 x 8 block means, p90/p10)
  4 to 3.5 stops, 0 at 7.0; face sharpness 4 from 30, 0 at 5 (log); person
  blown, largest region 4 to 1% of the person, 0 at 6%; total 4 to 3%, 0 at
  15%. Fitted to the largest face/most confident person of every frame of
  Witchy (1688 faces) and Gertrude (283), extremes checked by eye. Not fitted
  to labels. The face-sharpness one is the least sure: it depends on light and
  ISO (Witchy median face 430, Gertrude 79).
- **Results with these** (issues per frame, any grade under 4 / under a B):
  Witchy 1797: subject-blown 118 / 15, face-uneven-light 134 / 13,
  face-dark 5 / 1, face-bright 7 / 1, face-darker-than-background 6 / 1,
  face-soft 6 / 3. Gertrude 285: face-soft 91 / 51 (the frame's own "soft"
  already flags 277), face-darker-than-background 13 / 1, face-uneven-light
  32 / 1, subject-blown 8 / 7, face-dark 2 / 2. Named frames: `_T1A9609`
  (face in shade against bright sky) face -3.6 stops, F; `_T1A9709` face 236
  of 255 in direct sun, face-bright 1.2; `_T1A9210` / `_T1A9622` (white dress
  in full sun) 2.8% / 3.1% of the person in one blown patch, subject-blown
  1.3 / 1.5; `_T1A9218` half-shadowed face, left vs right -2.2 stops, 2.2.
- **JW's dappled-dress frames are NOT separated by the blown measure.** In the
  person box, blown (>= 251) / largest region: `_T1A9103` 1.6% / 0.7%,
  `_T1A9133` 0.3% / 0.1%, `_T1A9283` 0.2% / 0.1%, `_T1A9553` 0.2% / 0.06%,
  against the shaded `_T1A0031` 0.4% / 0.15% and `_T1A9913` 0.9% / 0.5%;
  near-white (>= 235) 3.7%, 2.3%, 0.7%, 1.3% against 2.0%, 2.7%. The sun
  patches on those four dresses are bright but not clipped in the camera's
  JPEG, and the box also holds sky and background, so neither line moves. The
  box measure does catch a dress in full sun (above). What might: a person
  mask instead of a box (the masking trial), or a "dappled" measure (local
  light contrast on the subject) rather than clipping. For JW: is the dapple
  itself the problem, or only clipping?
- **One shared session pair, 4 ONNX Runtime threads, lent under a mutex**,
  opened once per process (the first frame that needs it: found, sha256-hashed
  and opened in ~420 ms). Measured on 60 Witchy frames with 5 chore threads:
  1 pair x 4 threads 17.3 s wall, peak 1.33 GB; 1 x 6 15.3 s, 1.40 GB; 2 x 2
  17.8 s, 1.58 GB; one pair per thread (5 x 1) 18.9 s, 2.25 GB. 4 rather than
  6 so detection leaves two cores free. ONNX Runtime starts its threads
  through a thread manager that puts them at the lowest priority, like the
  chore threads (`OpenOptions.on_thread_start` in crates/vision). Reverse:
  `SESSIONS` / `THREADS` in subjects.rs.
- **Cost.** Per frame, release, 5 chore threads: shared downscale 86 ms
  (integer box average + Triangle; a Triangle resize from 45 MP took 315 ms),
  RT-DETR 205 ms, YuNet 19 ms, tiled pass ~50 ms on the 8% of frames that
  need it, box measures 27 ms; ~345 ms of CPU on top of the decode. Whole
  folder through `analyse_folder` (the real chore): Witchy 1797 frames, before
  subjects 403 s; a collection already measured, reached for subjects 423 s
  (one more decode per frame, once); a new import's first pass 617 s (and
  786 s in a second run with JW's machine busier), against 403 s. Gertrude
  285 frames, first pass 109-130 s.
- **Models found by `subjects::models_dir`**: `STORYLIGHT_MODELS`, else a
  `models` folder next to the exe or above it; a dev build finds the repo's
  `models\` (`crates\vision\fetch-models.ps1`). Nothing is bundled and no
  installer change was made (small/large tiers undecided). Missing models: no
  detection, no decode for it, "detector not available" and why in Analysis.
- **Build and size.** ONNX Runtime is linked into the app: debug
  `storylight.exe` 59.1 MB against main's 37.0 MB (main's exe from a002671;
  +22 MB, ~all ONNX Runtime). A cold build of the crate was 9.4 min in the
  trial (incl. the 31 MB download, cached after); in this worktree with
  sccache the cold `cargo test --no-run -p storylight-library -p
  storylight-vision` took 4.5 min. crates/vision is now in `default-members`.
- **JW's answers (2026-08-30):**
  - Dappled light on the subject: at most a TAG, "super-low priority, not
    sure we can do a good job with it" (todo #183; needs a person mask).
  - Face sharpness SHOULD affect the rank, together with eyes open and blown
    pixels; RT-DETR must stay optional so it can be removed later
    (wt/facerank is building this).
  - Still open: judge every sizeable face in a group (todo #174; AI
    recommendation: yes, the worst face counts); release-time model delivery
    (todo #175).

## 2026-08-29 - dev mode session ("devmode")

JW's rulings (dev mode off by default, the dev tools and their rules, the
todo store replacing TODO.md, worktrees in `C:\Users\jw\storylight-wt`) are in
CONTRIBUTING 1-2.

**DECIDED by JW (2026-08-29), recorded by devfollowup:**

- **sccache is ON** (JW: "No, we will forget to turn it on"). The repo's
  `.cargo/config.toml` sets `[build] rustc-wrapper = "sccache"`, committed,
  so every worktree and session uses it. devmode measured
  `cargo test -j 2 --no-run -p storylight -p storylight-mcp`: empty cache
  662 s, same worktree with a fresh `target/` 300 s (88% hits), a fresh
  worktree 629 s with 0 hits (it put this down to rustc's working directory
  being in the key). **But devfollowup's first build in its brand-new
  worktree, against that same cache, got 312 hits and 149 misses (68%),
  `cargo test -j 2 --no-fail-fast -p storylight -p storylight-mcp` in 529 s
  including the tests** (sccache-skipped: 114 crate-type, i.e. proc-macros
  and bins, 8 incremental). Why the two fresh worktrees differ is not
  known; the docs now say a new worktree may or may not get hits.
  Checked before landing (devfollowup): a cold server starts
  on the first rustc call, and two builds started together with no server
  running both succeed and share one server (3 of 3 tries); a missing
  sccache stops cargo with "could not execute process `sccache rustc -vV`
  (never executed) ... program not found", and the install command is in
  CONTRIBUTING 1, README and docs/app.md; `RUSTC_WRAPPER=""` builds without
  it. `CARGO_INCREMENTAL` is left alone. The 1 GiB measurement cache at
  `C:\Users\jw\AppData\Local\Mozilla\sccache\cache` is now the live cache.
  **Cache cap: sccache's default 10 GiB, not set** (devfollowup's call): it
  evicts oldest first, a cold workspace build adds about 1-1.5 GiB, so it
  holds the last several worktrees' dependencies, and C: has ~250 GB free;
  a cap would have to be `SCCACHE_CACHE_SIZE` in the environment of whichever
  build starts the server, which no config file can guarantee. Reverse:
  set `SCCACHE_CACHE_SIZE` as a user environment variable and run
  `sccache --stop-server`.
- **A waiting build lease times out after an hour without a check-in**, as
  the final state `timed_out`, listed by `build_lease_list {all:true}`
  and never promoted. Built by devfollowup; its own calls inside the ruling
  are in the next list.
- **One active claim per todo stays**: a second agent claiming a claimed todo
  is refused and told who has it.
- **The dev store stays un-backed-up** (`storylight-dev.sqlite` in `.git`;
  the export is `todo_list {status:'all', format:'markdown'}`).
- **`scripts/build.ps1` stops only the exes built in its own checkout**
  (JW 2026-08-30, "fix those things", after leaving it on 08-30): processes
  whose file is under that checkout's `target\`. The app is asked to close its
  window (its exit handler runs); still open after 15 s, the build stops and
  says so rather than killing it. The relay, which has no window and no state,
  is stopped outright. The 15 s and the relay handling are mine. Reverse: a
  longer wait, or asking before stopping the relay.

**devfollowup's calls inside the lease ruling (2026-08-29):**

- **Checking in is any dev-tool call that names the lease's agent as its
  `agent`**: creating or updating the lease, `build_lease_list {agent}`
  (the poll a waiting session already makes; `agent` was added to it for
  this), a status, a claim, a schema claim. `status_list` and
  `claim_list` are left out because their `agent` is a filter, which any
  session can pass. Why not only lease calls: a session posting status or
  claiming work is plainly alive. The hour is `WAIT_TIMEOUT_SECS` in
  devtools.rs. Reverse: change `caller` in devtools.rs.
- **The queue is replayed in time order on each look**: a holder that lapsed
  while nobody was calling frees its place at its expiry time, and the next
  waiter still live at that moment is promoted then; a waiter is timed out at
  the hour after its last check-in. A promoted lease's estimate counts from
  that moment or from now, whichever is later (zoom-ui, 2026-08-30, the
  reviewer's finding), so a place that freed while nobody looked isn't used up
  before its agent sees it holding. Reverse: count from the moment it freed. So a lease's final state doesn't depend on when someone next
  happens to call.
- **Polling the queue writes under the store's write lock**, like creating or
  updating a lease, and a waiter is promoted only while a place is free in the
  same statement, so two polls at once never fill one place twice.
- **A holding lease past its estimate still ends `expired`, not
  `timed_out`.** Kept: it is a different rule (the estimate the agent gave,
  renewed before each command) from the waiting one (an hour of silence),
  and the two names say which one ended it.
- **Old stores are upgraded on open**: the `leases` table is rebuilt once
  with `timed_out` in its CHECK and a `seen_at` column (rows kept).

**devmode's calls inside JW's rulings:**

- **cargo-sweep** runs at the end of `scripts/build.ps1` after a successful
  build: `cargo sweep --time 14` (env `SWEEP_DAYS` to change), which deletes
  this checkout's build products unused for 14 days. Reverse: delete those
  lines.
- **The dev store is `storylight-dev.sqlite` in the repo's shared `.git`
  folder** (`C:\Users\jw\storylight\.git\`), found with `git rev-parse
  --git-common-dir`. Why: the data is about the repo, every worktree reaches
  the same file, `git clean` never touches `.git`, it is outside `%APPDATA%`
  so an agent-launched app or a shell sees the same file as JW's app, and it
  is not the photo catalog (whose migrations and backups stay separate).
  Reverse: change `DB_FILE` / `resolve` in devtools.rs and move the file.
- **The repo and the worktree root default from the exe**: the repo is the
  checkout the exe was built in, the root is `<main checkout>-wt`. Both are
  settings (Settings > Advanced) for when that guess is wrong.
- **One live build lease per agent**, and a promoted waiting lease gets its
  full estimate from the moment it starts holding.
- **Schema-number claims are their own small resource**
  (`schema_claim_add/set/list`), not a todo kind: a unique index
  makes "two sessions can't both claim v15" a database guarantee, which is
  what the commit-to-main rule bought before, and a number below the app's
  `CURRENT_VERSION` is refused.
- **Imported done items** carry a `done` claim by `TODO.md import` (no branch,
  no worktree), so their status derives like any other's. TODO.md's section
  notes are kept per section; its "Product decisions" bullets became todos
  171-173; the "Planned mutations refactor" prose moved to
  `docs/design/mutations-refactor.md`.
- **No list_changed on toggle.** The app can't push a notification today (the
  relay reads one reply per request), so a session sees the dev tools only if
  dev mode was on when it started, as JW allowed. The relay's
  while-the-app-is-down list leaves the dev tools out.

## 2026-08-30 - masking trial (masktrial session, for JW)

**ON HOLD (2026-08-30): JW rules after the reviewer's findings are fixed**
(todo #176: the sky colour key returns nothing on darker skies, including a
deep-blue daytime sky; the DirectML timings below are back-to-back figures,
per-frame they are b1 278 ms, l2 451 ms, m2f 565 ms; the licence notes omit
the training datasets' terms). Read the list below with that in mind.

AI recommendations from @docs/design/masking-trial.md (31 real frames, crops
at 100% in `C:\Users\jw\storylight\trial-out\mask\crops\`; JW to rule):

- **Small model in the app: EfficientViT-Seg B1 (Apache-2.0, 19 MB, 0.13 s
  CPU)** for sky / foliage / water / ground, **plus a sky colour key and a
  full-resolution guided filter** as the edge step. With the key, b1's sky
  mask matched Mask2Former's at every sky edge looked at (twigs and leaves
  out, sky between them in); without it, no model's raw mask did. Reverse:
  `refine::colour_key` is one function; drop it if JW finds its cut-outs
  wrong, and the sky edge falls back to the model's ~50-150 px soft ramp.
- **Subject masks: BiRefNet lite (MIT, 224 MB), not full (973 MB)**, with the
  full-resolution guided filter; no visible gain from full. ~5.7 s on the CPU,
  so "on request", not a background pass. It removed the GPU device on its
  first DirectML run on this machine, so CPU until that is understood.
- **Optional large download: Mask2Former Swin-L (MIT, 913 MB)** for better
  region labels (b1 called horses person and snow water; m2f didn't). 3.0 s
  CPU, 0.35 s DirectML here.
- **Never the fast 2048 px guided filter on a person mask** (it pulled bokeh
  into the mask). Tiling the semantic model (`b1t`) is not a way to more
  detail (it lost Em in one crop).
- **Masks are edits: store the computed mask with the edit**, plus the model
  id, model sha256, input size, refinement and its parameters; recompute only
  on request. DirectML and CPU agreed to 4 decimals here, but ONNX Runtime
  doesn't promise identical results across providers or versions.
- Calls made inside the trial (masktrial's, reversible): Mask2Former's
  per-class scores are shared out per pixel before grouping (they can sum
  past 1); each semantic model is exported at a fixed size per orientation
  (dynamic exports were wrong at the other orientation and the export script
  now refuses them); `preview_rgb_full` added to crates/ingest for 100%
  crops (guarded like `preview_rgba8`; nothing in the app calls it).

## 2026-08-30 - licence (JW, relayed by the photo-session coordinator)

- **Storylight stays GPLv3-or-later** (JW asked whether MIT would do; after
  hearing the trade, "gplv3 is fine"). Why it was GPL in the first place:
  @docs/SPEC.md §14, to be free to port darktable/RawTherapee code (none is
  ported yet). The repo now has the licence text at `LICENSE` (919519f,
  GitHub's copy of GPL-3.0, 35149 bytes; gnu.org is unreachable from this
  machine). Consequences: AGPL-3.0 models are usable (GPLv3 section 13);
  non-commercial / research-only weights are not.

## 2026-08-30 - tags in the Analysis view (analysistags session, for JW)

JW asked: *"Make sure tags appear in the analysis screen."* Calls made
building it (analysistags', reversible):

- **Tags is the first section**, above Light, so a frame's tags are the first
  thing read. Reverse: move `Box::new(Tags)` in `presenters()`
  (crates/library/src/presenter.rs).
- **Develop-state tags come from the catalog's stored stats, not the analysis
  record's**, because search reads the catalog's. A frame the image-stats pass
  hasn't reached shows a dash for that kind even when the Colour and Light
  rows have numbers. The two are the same measure of the same preview once the
  pass has run. Reverse: pass `m.stats` instead of `stored.stats` to
  `FrameTags::of` in `FrameFacts::from_measured` (search and report could then
  disagree until the pass runs).
- **A kind with no tags is a dash**, whether nothing was measured or nothing
  applied; the row's tooltip says which inputs it needs.
- **Tags are chips** in the view (`.an-chip`), and plain `a, b` text in
  `get_frame_analysis`.
- **Analysis records are now keyed case-insensitively** (the catalog's
  lowercased key), a fix the agreement test forced: search looked records up by
  the catalog's lowercased path while the chores wrote them under the path's
  own case, so `search_by_tag person/people/face/no-people` found nothing for
  any path with a capital letter (every real one, `E:/Photography/...`) since
  the subjects merge. A record under the old key is still read and moved by the
  next `measure`, so nothing is decoded again; until a chore or Analysis
  reaches a frame, search still misses its people tags. Reverse: not
  advisable; `record_file` in crates/library/src/analysis.rs is the one place.

## 2026-08-30 - subjects review fixes (zoom-ui, JW: "fix those things")

- **The ranking and metrics actions never run the detectors; the chores and
  the Analysis view do.** `rank_stack`, `get_frame_metrics` and the
  `render_frames` minimum-score check work from whatever detections are stored,
  so a frame the pass hasn't reached ranks without its face and person
  measures until it does. The detectors run in four places: the collection
  quality pass, the image-stats chore, `analyse_folder` after an import, and
  the Analysis view (and MCP `get_frame_analysis`), which detects on demand for
  the one frame you open, so it can wait (about 0.35 s a frame, longer behind
  the chore holding the detector sessions, which run at the lowest priority).
  This entry used to say only the quality pass detects (corrected 2026-09-06,
  audit DEC-2, #232). **JW to choose:** keep the Analysis view detecting on
  demand (recommended: it is the "look closely at this frame" view, and the wait
  is the cost), or have it read only stored detections and say "not measured
  yet" for a frame no pass has reached. Reverse of the ranking rule: let those
  actions detect too.
- **A failed detection is remembered per models id**, so the same models don't
  decode that frame again on every pass; new models (a new id) try once more.
  Reverse: retry after some time instead.
- **A session pair whose run panics is dropped, not lent out again**, and a
  fresh pair is opened by the next caller. Reverse: reuse it (risks a session
  left mid-run).

## 2026-08-30 - tone measurements stored, a Tone section, one grade letter (tonestore session, for JW)

JW's rulings (2026-08-30, relayed by the coordinator), built:

- **A. Store tone measurements, not scores.** The analysis record keeps
  `tone_measure` (`ToneMeasure`: clipped highlight and shadow shares, mean
  brightness, brightness spread, colourfulness) and the exposure, contrast and
  colour sub-scores are judged from it through `rubric::tone` on every read
  (`Measured::tone_scores`). No `ANALYSIS_VERSION` bump. A record from before
  keeps its scores until a pass that wants tone reaches it; that pass measures
  the cached 320 px thumbnail and stores the measurement (decoding the preview
  only when no thumbnail is cached). Measured on the 1797-frame Witchy shoot
  (read-only probe, `real_records_score_identically_from_the_measurement`):
  every frame had a cached thumbnail, so filling costs no decode at all:
  1.2 ms to read the thumbnail + 1.0 ms to measure it per frame, 3.9 s for
  the shoot, plus one small record write each (test build, not release).
  Every one of the 1797 frames' scores judged from the measurement was
  bit-identical to its stored scores. A frame with no cached thumbnail costs
  one preview decode, once (about 0.9 s on a CR3).
- **B. A Tone section in Analysis** listing each tone measurement with its unit
  and the grade it feeds.
- **C. One grade letter** (JW: "yes shared"). `crates/metrics` had its own
  rounding rule (0.5 to 0.7 was a D there, an F everywhere else). Metrics is a
  leaf crate and must not pull in the library's image stack, so the rule moved
  to a new dependency-free crate, `crates/grade` (`storylight_grade::letter`),
  which both the library's `Score::letter` and metrics' `Score::grade` read;
  metrics' colour `band` is now the letter's colour, so the two can't drift.

Decided while building it (tonestore's, reversible):

- **Placement:** Tone is its own top-level section, right after Light. (Superseded 2026-10-03, #679: JW said "yes merge"; Light and Tone are one Light section.)
  Reverse: move `Box::new(Tone)` in `presenters()` or make it a Light
  subsection.
- **What moved, what stayed.** The "Contrast score" (Light) and "Colour score"
  (Colour) rows are gone: they were the Tone contrast and colour grades over
  four, so a repeat. Light's "Mean brightness" and "Contrast (spread of
  brightness)" are a *different* measurement (the 512 px develop-state stats
  the tags read, not the 320 px thumbnail the rank reads; the numbers differ
  slightly), so they stay, renamed "Mean brightness (512 px)" and "Brightness
  deviation (512 px)" with tooltips pointing at Tone. Hiding them would hide
  what the underexposed/flat tags are judged on. Light also keeps "Exposure
  score (rank)", the rank's exposure: the Tone exposure grade capped by blown
  area and the light on the person, so not the same value. **Closed by JW,
  2026-08-30: "yes consistent please"**: tone and stats are now one
  measurement from one image, and the 512 px rows are gone (see the
  onebright entry below). Since then the record's tone measurement is
  `stats` (`tone::ImageStats`), not `tone_measure`, and the clip line is 251.
- **The old scores stay readable** as a fallback (a record without
  `tone_measure`), because a pass can fail to fill the measurement (the file
  locked by another program, no thumbnail and an undecodable preview). Once
  filled, the old scores are dropped from the record. New records never write
  them.
- **serde_json `float_roundtrip` is on** (crates/library/Cargo.toml; Cargo
  features unify, so the whole app parses floats exactly, about 2x slower
  float parsing, negligible here). Without it an f64 could come back one ulp
  off and a score judged from it could differ from the one judged at measure
  time.
- **Other stored scores looked for:** the analysis record's sharpness, stats,
  blown area and subjects are measurements; the catalog's `stats_json` is
  `ImageStats` (measurements); the rank and frame-quality scores are not
  cached anywhere on disk (the UI's `qualityScores` is in memory, recomputed
  by `library_quality`). One judgement is baked into stored data: the person
  and face detection thresholds (`subjects.rs` `PERSON_THRESHOLD` etc.) decide
  which boxes are stored. It is versioned (`RULES_VERSION` in the models id, so
  a change re-detects), and storing every box down to a floor instead is a
  bigger change, so it is reported, not changed.

## 2026-08-30 - faces in the rank, eyes, person model optional (facerank session, for JW)

JW's rulings (2026-08-30): face sharpness counts in the RANK, with eyes open
and blown; weights aren't due, so pick the least-weighting design; keep
RT-DETR removable; find a GPL-compatible eye model, trial it, integrate only
if reliable. Built on wt/facerank; the trial is
@docs/design/eye-state-trial.md. AI calls, each with what would reverse it:

- **Eye model: MediaPipe Face Mesh V2 + Blendshape V2 (Apache-2.0, Google's
  own training data), converted to ONNX locally** (`export-face-mesh.py`,
  checked against TFLite). Rejected: classifiers on CEW / MRL Eye (dataset
  terms unclear), 300-W / InsightFace landmark models (non-commercial).
  Reverse: remove `facemesh_v2.onnx` / `blendshapes_v2.onnx` from `models/`;
  everything else keeps working without them.
- **Integrated, because it never called an open eye closed**: 0 of 20 open
  eyes in 48 hand-labelled faces (52 drawn, 4 not faces), 11 of 17 closed
  found (11 of 12 where the mesh could follow the face). **Looking down is NOT
  separated from closed**: 8 of 11 faces looking down with the lids lowered
  read as closed, and nothing the models give (look-down, lid opening, a
  second aligned pass) separates them. So the rubric reads lids, and the
  `eyes-closed` issue says "lids lowered to look down read the same". JW
  answered (below): tell them apart by burst and head tilt, built as a second
  change on the same branch.
- **Rank: no new weight.** With a judged face, the face's sharpness REPLACES
  the whole frame's in the 0.60 sharpness slot (log ramp 5..800,
  `FaceSharpnessRank`; the acceptability ramp's 5..30 would score both test
  shoots' faces 4 and separate nothing), and the eyes' grade CAPS that
  sub-score (as blown caps exposure): a blink costs up to 2.4 points. Blown is
  unchanged (it already caps exposure). Reverse: `rank_parts` in
  crates/library/src/lib.rs, one block each.
- **Eyes thresholds**: judged only when Face Mesh is 0.5+ sure of the face;
  4 up to blink 0.5, 0 from 0.7 (open eyes read 0.01-0.48, lowered or closed
  lids 0.48-0.81). One eye closed counts (the more-closed eye decides).
- **RT-DETR optional** (`subjects::ModelSet`): YuNet is the only required
  model; RT-DETR and the eye pair each switch on what they add. Without
  RT-DETR: no people listed, no `person`/`people`/`no-people` tags (a frame
  isn't "nobody" when nobody looked), no subject-blown, nothing penalised; face
  features, rank and eyes unchanged. `STORYLIGHT_PERSON_DETECTOR=off` runs that
  configuration with the file present. The tiled face pass's trigger without
  RT-DETR is "no face found at all" (`TileTrigger::NoFace`). Measured
  (release `subjects_probe`, 2 workers, models + rules2): on the 55
  person-trial frames the faces found were identical with and without RT-DETR
  (Witchy 30: 27 frames with a face, the same tiled face; Gertrude 10, beer
  choir 10: the same 46 and 58 faces). On all 207 Roadside Flowers frames
  (no people) the no-face trigger tiled 203 of them and found 0 faces; a tiled
  frame costs median 47 ms (p90 65). Even so, the whole detection costs less
  without RT-DETR: median 160 ms a frame against 324 ms with it (RT-DETR
  alone is ~205 ms), 46 s against 69 s for the shoot.
- **Eye pass limits**: faces 64 px or taller in the full preview, the 6
  largest per frame, one ONNX Runtime thread per eye model (on the chore
  thread, at the lowest priority like every session). Measured cost (release
  `subjects_probe`, 1 worker so no waiting for the session pair): median
  21 ms a frame on the Witchy trial frames (one face each), 61 ms on the beer
  choir (5-6 faces each), 91-99 ms on Gertrude (up to 6 read), so about 15 ms
  a face for crop + Face Mesh + blendshapes. A frame with no face costs
  nothing. With 2 workers sharing the one session pair the stage also counts
  the wait for the pair (up to ~190 ms with RT-DETR on).
- **Head pitch is stored with the eye reading** (`Eyes.pitch`, degrees from
  Face Mesh's forehead-to-chin depth) so the burst / head-tilt rule (JW,
  below) can read it without a second re-measure.
- **`RULES_VERSION` 1 -> 2**: every stored detection is re-measured once (one
  more decode per frame the first time the quality chore reaches it; Witchy
  measured ~420 s for that kind of pass), so eyes and the new id appear
  everywhere.

JW's rulings on the above (2026-08-30, relayed by the coordinator):

- **`RULES_VERSION` 2: yes**, turn it on and re-check existing photos (one
  re-measure per frame, once).
- **The no-face tiling trigger without RT-DETR: accepted** ("I guess that's
  fine").
- **Lowered lids vs closed eyes: tell them apart, "use burst and head
  tilt"**: a blink is brief, a deliberate downward look holds; head pitch as
  the tiebreaker. Built as a second change after this one landed (its own
  entry below).

## 2026-08-30 - eyes judged in the burst, head tilt as the tiebreak (facerank session, for JW)

JW's ruling (2026-08-30): tell lowered lids from closed eyes, "use burst and
head tilt": a blink is brief, a deliberate downward look holds. Built on
wt/facerank after the face rank landed; the trial and its numbers are
@docs/design/eye-state-trial.md, "Burst and head tilt". AI calls, each with
what would reverse it:

- **A run, not a majority.** The brief said "lowered lids in a minority of
  the burst = blink, across most = pose". Tried as written (a window of
  frames, the lowered share): precision 0.80, recall 0.47, and two
  looking-down faces still penalised, because a held look and the open frames
  after it share any window. Built instead: lowered lids on 3 or more frames
  in a row (each within 1 s of the last) are held, a pose; fewer, beside open
  eyes, a blink. Same idea (brief vs held), better on the labels. Reverse:
  `rubric::face::burst_at`.
- **Constants** (`rubric/face.rs`): `BURST_GAP_S` 1, `HELD_RUN` 3,
  `HEAD_DOWN_DEG` 8, fitted on the 52 labelled faces and their neighbours.
  Before (per frame): 19 called closed, 11 closed + 8 looking down,
  precision 0.58, recall 0.65. After: 8 called, all closed, precision 1.00,
  recall 0.47; no open eye or looking-down face penalised. Small sample; the
  constants are tentative.
- **Eyes closed on purpose and held count as a pose too.** Two of the closed
  faces no longer penalised are 8-9 frame closed-eye poses in the witch shoot
  (checked by eye). JW's rule says a held look costs nothing; a held
  closed-eye pose is the same thing to the rule. If JW wants held closed eyes
  penalised, that needs a way to tell them from a held look down, which the
  models don't give (the reason for this change). Reverse: return
  `EyesCall::Closed` for `Burst::Held` in `eyes_call`.
- **Head tilt only when there is no burst.** Head pitch alone doesn't
  separate them (looking down read -11 to +24 degrees, closed -18 to +16; the camera's height
  moves everything). Used as the tiebreak JW named: alone, a head bowed 8+
  degrees with lowered lids looks down (the trial's 3 such faces, 9.7-15);
  in a burst a blink is a blink whatever the head does. One closed face, bowed
  16 degrees and alone, is now called looking down. Reverse: `eyes_call`.
- **Where:** the burst needs neighbours, so it is judged where stacks are
  known, from stored records only (no decode): the collection quality pass
  (`library_quality` now reads the catalog's stacks and capture times, and
  `collection_quality_in_stacks` orders stacks and crowns winners from it) and
  MCP `rank_stack` (`rank_stack`). Single-frame views (Analysis,
  `get_frame_metrics`, the minimum-score check) judge the frame alone with the tilt;
  the Analysis tooltip says so. A frame without a capture time yet (the Load
  pass hasn't reached it) is judged alone. Head pitch was stored with the
  eye reading in the first landing, so this needs no re-measure.
- **Unverified in the app**: no real stack has been ranked through the app;
  the rule is tested on synthetic stacks and the trial data only.

## 2026-08-30 - blown area from the raw (rawblown session, for JW)

Fixes the reviewer's 14:05 finding #1 (a preview-blown frame scored as unusable
while its raw had headroom) and #4 (the Exposure score row's note now names
the blown cap). Code: crates/library/src/rawclip.rs (the count),
rawcheck.rs (which measure is used, the plan, the chore), the Develop tap in
app/src-tauri/src/library_cmds.rs (`offer_raw_clip`).

**JW's rulings (2026-08-30), as built:**

- "Use raw if present otherwise jpg": `rawcheck::blown_for_scoring` gives the
  issue, the rank's exposure cap and the Analysis rows the raw's numbers when
  the record has them, else the preview's. The Analysis view ("Judged on" row,
  "(raw)" / "(inferred from X)" / "(preview)" in the row names),
  `get_frame_analysis` and the `blown` issue text (so `get_frame_metrics`) say
  which.
- Only frames the preview flags (blown grade under 4) get a raw check; a
  preview-clean frame is taken as raw-clean. **Verified on Witchy (below): 0 of
  200 preview-clean frames is clipped in the raw.**
- Stacks: per stack, the frame worst in its preview is checked first; clean
  clears its siblings, clipped marks similar siblings likely clipped and they
  are checked later. Never across exposures. Inferred values are stored as
  inferred with their source frame and shown as such, never as measured.
- Develop: every raw `decode_raw` produces is counted (tens of ms) on another
  thread and stored as measured, without the open or the render waiting.
- The background check is the lowest chore: it waits for grouping scans and
  every other analysis chore, and starts only when a collection's quality pass
  finishes (opening it), never in bulk at startup.

**Refinements I made (reversible):**

- **Blown in the raw = every channel clipped** (R, both G, B at 99.5% of the
  white level, per 2x2 quad), not any channel. Any-channel clipping is usually
  green alone, which the pipeline's highlight reconstruction rebuilds from the
  other two (crates/pipeline/src/lib.rs `reconstruct_highlights`, the same
  neutral-versus-coloured split find_blown.rs draws). On Witchy, any-channel
  would flag 13 of 200 preview-clean frames (breaking the "the JPEG clips
  first" assumption JW's ruling rests on) and keep 84 of 324 flagged frames
  flagged; all-channel flags 0 and 9. Both are counted and shown (the "Any
  channel clipped (raw)" and per-channel rows, ungraded). Reverse: score
  `RawClip::any` in `RawClip::as_area`.
- **Same exposure = EV at ISO 100 within a third of a stop** (from the
  catalog's EXIF shutter, aperture, ISO); a frame without EXIF is never
  inferred. Reverse: `SAME_EXPOSURE_STOPS`.
- **Clean is inferred only with a 2x margin**: the source must still grade
  clean with twice its raw blown area, and have at least as much blown in its
  preview as the sibling, in total and in its largest patch. Without the
  margin, 2 of 231 inferred-clean frames were clipped in their own raw
  (_T1A0710/0711 from _T1A0703, grades 3.66 and 3.42, a B); with it, 0 of 215,
  for 109 decodes instead of 93. Reverse: `CLEAN_MARGIN` = 1.
- **"Similar" for likely clipped = a preview grade at most 0.5 better** than
  the clipped source's. Reverse: `SIMILAR_GRADE`.
- **The check decodes one frame at a time** on its own lowest-priority
  thread, not on the 5-thread chore pool: concurrent rawler decodes were
  slower in total on this machine (numbers below). Reverse: `raw_check_pool`.
- A file with no countable raw (JPEG, TIFF, DNG/linear, non-Bayer, or one
  rawler refuses) is stored as `unavailable` and keeps its preview measure.
- The view re-reads scores on `quality/stale`, published after each round.

**Measured (2026-08-30, release, i5-11600KF 6 cores / 12 threads, R5 CR3 on a
SATA SSD, Lightroom open; the second run overlapped other sessions' cargo
builds):** sensor-plane decode alone (`rawler::decode_file`) median 1144 ms,
p90 1212 ms, one thread, cold; the clip count median 21 ms, p90 23 ms. Wall
time per frame: 1 thread 1.19 s (clean run) / 1.64 s (with builds running),
2 threads 1.20 s, 3 threads 1.13 s (6 frames), 5 threads (the chore pool's
size here) 2.46 s and 3.14 s, and 5.11 s on the same frames already in the OS
file cache, so it is CPU or memory contention, not the disk. Witchy: 1797
frames, 324 flagged by the preview, 86 stacks. At the chore's one thread
(1.2 to 1.6 s per frame): (a) every frame 36 to 49 min, (b) the 324 flagged
6.4 to 8.9 min, (c) flagged with the stack plan 109 decodes, 2.2 to 3.0 min
(the first round, one per stack and exposure, 51 frames, about 1 min). JW's
earlier estimate of ~12 min assumed 0.8 s and 2 threads over every frame.

**What the raw changes on Witchy** (all 324 flagged frames counted): preview
grades A 116, B 180, C 13, D 10, F 5; raw (all channels) A 320, B 3, D 1. The
one D is _T1A0246 (preview 4.7% blown, an F; raw 1.5%, largest patch 1.3%).
Median grade gain 0.76, p90 1.44.

Not done: the Analysis view does not refresh itself when a raw count arrives
for the frame on screen (`analysis/raw-blown` is published; nothing listens
yet). Unverified in the app (main's exe not rebuilt by this session).

## 2026-08-30 - one brightness and contrast measurement (onebright session, for JW)

JW's ruling (2026-08-30, relayed by the coordinator): **"yes consistent
please"**: make the develop-state stats (512 px stats image, the tags) and the
tone measurement (320 px thumbnail, the rank) one measurement from one image,
so every brightness and contrast value in the app agrees and each shows once
in Analysis. JW accepted that scores and tags shift slightly. Built:

- **One measurement, `tone::ImageStats`, from the 320 px thumbnail.** One
  pixel pass gives everything both used to: mean, deviation and 5-95% spread
  of brightness, clipped highlights and shadows, bright and dark area,
  saturation, colourfulness, channel means. The analysis record's `stats`
  field and the catalog's `stats_json` hold it; `ToneMeasure` and
  `Measured.tone_measure` are gone. Tags (`tags_from_stats`), the rank's
  exposure/contrast/colour (`rubric::tone::sub_scores`) and the Analysis view
  read the same numbers. Rubrics unchanged, still in `rubric/`.
- **Why the thumbnail, not the 512 px image** (onebright's call): cost
  decides it. The thumbnail is cached for every frame the grid has shown
  (all 1797 Witchy, 799 concert, 883 garden frames had one), so moving every
  existing frame costs no decode: 1.4-2.3 ms a frame read + measure (debug
  build), about 3-4 s for Witchy. The 512 px image exists only inside the
  preview decode (~0.9 s a CR3), so re-measuring the rank's tone on it would
  mean re-decoding every frame (~27 min of CPU and ~80 GB read from E: for
  Witchy alone). Decode-once is kept either way: a new frame's one analysis
  decode makes the thumbnail and the measurement reads it. Accuracy: these are
  whole-frame averages and percentiles; 68 000 pixels measure a mean to well
  under 0.1 of 255 (measured: the mean moved by 0.02 median, 0.21 at most).
  The thumbnail's JPEG compression (quality 75) softens fine detail and colour
  a little: deviation is ~1 lower on Witchy, saturation lower (the 57 new
  `muted` tags below). It is also the image the user looks at in the grid.
  Not changed: a raw's cached thumbnail may come from the camera's smaller
  embedded thumbnail (the grid path) or from the full preview (the analysis
  decode), whichever made it first; both are the camera's render of the frame.
- **Definitions** (onebright's call): the clip lines are the blown-area
  measure's (luma 251 or more, 4 or less, on the exact luma), where tone had
  used whole-step bins from 250, so `blown-highlights`, the exposure grade's
  clipped highlights and the blown area all count the same pixels as white.
  The mean is exact (tone had used the whole-step histogram's). That line
  change is what moves exposure grades, always up (fewer pixels count as
  clipped). Reverse: count `clip_high` from the rounded histogram at 250 in
  `tone::measure_rgb`, which restores every exposure score exactly (the probe
  below reproduces the old ones bit for bit) but moves `blown-highlights`
  off the blown area's line.
- **Versioning, no `ANALYSIS_VERSION` bump.** A bump discards the whole record
  (sharpness, blown area, subjects), so every frame would be decoded and run
  through the detectors again (~0.9 s + ~0.35 s a CR3). Instead the
  measurement carries its own `v` (`tone::STATS_VERSION` = 1; old ones read as
  0). A record or catalog row that isn't current is measured again from the
  cached thumbnail by the next pass that wants stats (the image-stats chore on
  collection open, the quality pass, the Analysis view); only a frame with no
  cached thumbnail costs a decode, once. The image-stats chore now skips only
  catalog rows whose stats are current (`stats_json_is_current`, read through
  `analysis_under`), so every catalog row is rewritten once. Until then old
  stats still give tags, and old stored `tone` scores still give the rank.
  `Catalog::paths_with_stats` is gone (nothing else used it).
- **Analysis layout** (onebright's call): Tone holds the whole measurement,
  each row with its grade and naming the tag it feeds (clipped highlights,
  clipped shadows, mean brightness, brightness spread, brightness deviation,
  bright area, dark area, colourfulness); Colour shows the rest of it
  (saturation, channel means, cast). Light is the rank's exposure score plus
  Blown out; its "Mean brightness (512 px)", "Brightness deviation (512 px)",
  "Crushed and dark" and "Bright area" rows are gone (now Tone rows). A record
  that isn't current shows dashes in Tone and Colour, never the old image's
  numbers. Reverse: rows move between presenters in `presenter.rs`.
- **Still two contrast measures**, each shown once: spread (95th minus 5th
  percentile) is graded (contrast), deviation (standard deviation) feeds the
  `flat`/`high-contrast` tags. They are different quantities, so a frame can be
  tagged `flat` with a B contrast grade. Making the tags read the spread is a
  threshold choice for JW, not made.
- **Blown area keeps its 512 px copy of the preview** (it needs connected
  regions, and rawblown's raw check is calibrated on it), with the same white
  line, so "Blown pixels (preview)" and "Clipped highlights" can still differ
  by the image (512 px preview vs 320 px thumbnail). Reverse: measure
  `blown_of` on the thumbnail too, which needs rawblown's 2x clean margin
  re-checked.

Measured before landing (read-only probe
`analysis::tests::one_measurement_shift_on_real_records` on the real caches,
stack joins by a script on a copy of the catalog). Gertrude Award Ceremony was
never analysed (no records, no catalog stats), so nothing shifts there; the
concert and garden shoots stand in. Witchy compares against the records'
stored scores (the probe's copy of the previous formula reproduces all 1797
exactly); concert and garden have catalog stats but no records, so their old
scores are the previous formula on the same thumbnail and their rank has no
sharpness (neutral for every frame), which makes their stack winners
tone-only, an upper bound.

| | Witchy (1797) | Concert (799) | Garden (883) |
|---|---|---|---|
| Frames whose develop tags change | 131 | 20 | 24 |
| Tags added / removed | muted +57; low-key -31, warm-cast -17, blown-highlights -11, high-contrast -7, crushed-blacks +4/-4, underexposed -1 | flat +7, low-key -8, warm-cast -2, blown-highlights -1, underexposed -1, crushed-blacks +1, muted +1 | crushed-blacks +4/-3, muted +4, cool-cast -4, low-key -4, high-contrast -3, blown-highlights +1, vivid -1 |
| Exposure grade letter changes | 25 (24 B->A, 1 C->B) | 13 (B->A) | 41 (26 B->A, 15 C->B) |
| Contrast / colour letter changes | 0 / 0 | 0 / 0 | 0 / 0 |
| Stack winners changed | 6 of 64 stacks | 2 of 60 | 3 of 54 |
| Mean brightness shift (median / max) | 0.02 / 0.21 | 0.01 / 0.15 | 0.02 / 0.18 |
| Deviation shift (median / max) | 1.08 / 1.89 | 0.41 / 1.68 | 0.15 / 0.47 |

Every Witchy winner change is a near tie decided by the exposure line: e.g.
stack 849 (38 frames) _T1A9736 3.8127 -> 3.8156 against _T1A9733 3.8103 ->
3.8160; stack 797 (63) _T1A9081 3.7872 -> 3.7878 against _T1A9094 3.7841 ->
3.7891. Tag examples: _T1A0009 mean 70.13 -> 70.15, dark area under 60%, so
loses `low-key`; _T1A0134 gains `muted` (saturation under 10% on the
thumbnail); _T1A0145 mean 59.98 -> 60.01 loses `underexposed`.

## 2026-08-30 - faster landing: worktree seed + staging branch (staging-setup session, for JW)

JW's decision (2026-08-30, relayed by the photo-session coordinator): speed up
landing with (A) one shared build folder for all worktrees and (B) a
`dev-staging`-like branch where finished branches are tested together before
main. What was built, and where it differs from the ask:

- **(A) is NOT a shared build folder; it is a seed.** Measured: a shared
  folder (tried as cargo `build-dir` under `storylight-wt`, which cargo 1.97
  reads from a parent folder alongside the repo's sccache config, and which
  keeps each worktree's exes in its own `target\`) made a second worktree's
  first build 25 s instead of 885 s, but it is **unsafe**: cargo judges
  freshness by file times, so a branch whose files are older than another
  branch's last build in the folder reuses that branch's compiled code.
  Reproduced: worktree B's library test binary, reported fresh, contained a
  test that existed only in worktree A. JW's suggested `target-dir` has the
  same flaw (same fingerprints). Cargo's content-hash freshness
  (`-Zchecksum-freshness`) is nightly-only. So instead (staging-setup's
  choice): `scripts/worktree.ps1 new <name>` hard-links a **seed**
  (`storylight-wt\_deps`: a checkout's `target\` with our 11 crates and the
  incremental data removed) into the new worktree's `target\`. Third-party
  crates never differ between branches, so reusing them is always right; our
  crates compile from the worktree's own sources. Measured on main 4bd18ed,
  `cargo test -j 2 --workspace --no-run`: **885 s cold, 179 s seeded**;
  linking ~10 s, no extra disk (seed 4.8 GB of shared files). Reverse: delete
  `scripts/worktree.ps1` and `_deps`; plain `git worktree add` still works.
  Residual risk, unverified: a build that rewrites a seeded third-party file
  in place (same name: new compiler, changed tracked env var) changes the
  seed through the hard link; `worktree.ps1 seed` rebuilds it in ~10 s.
- **Why sccache never helped across worktrees** (the 0%/68% mystery in
  CONTRIBUTING): its key includes the output folder. A toy crate hit from a
  different project only when the target path was the same; a new worktree
  (new path) got 0 of 490. `SCCACHE_BASEDIRS` (sccache 0.18) didn't change it
  for Rust. The 68% case probably reused a path (unconfirmed).
- **(B) staging**: long-lived branch `staging`, worktree
  `storylight-wt\staging` (`worktree.ps1 staging`). Builders run their own
  crates' tests first (kept: a branch broken on its own shouldn't cost a
  combined run, and seeded worktrees make it cheap), merge `--no-ff` into
  staging (a merge commit, so it reverts alone), post STAGED; one staging run
  covers every branch staged before it: merge main into staging, full test
  set = `cargo test -j 2 --no-fail-fast --workspace` + ui-smoke; green ->
  main `git merge --ff-only <tested sha>` (the sha, not the branch name, which
  may have moved); red -> `git revert -m 1 <merge>` on staging, re-run, land
  the rest, hand back; re-staging needs revert-the-revert. No merging into
  staging while a run is going. Docs-only changes may still land straight on
  main. Full test set on 4bd18ed: ~35 s of tests once built, all green.
  Details: CONTRIBUTING section 1 "Landing through staging". Reverse: drop
  the section; land branches directly as before.
- **Dev tools**: no new tools. A staging run is one build lease (no claim:
  claims are for `wt/` branches); `max concurrent builds` stays 1.

## 2026-09-05 - non-raw images: 16 bits, wide files, size caps (todos 2, for JW)

Todos #334, #347 and #337. Calls 1 and 2 below are listed on #334 as JW's. As
of 2026-09-05 no ruling of his, relayed or direct, is on the todos, the status
board or the chat, so they are built the way the planner session recommended
(its plan review on #334), which keeps Develop working for these files until he
rules. Each says what reversing it takes.

- **A non-raw wider than the GPU's texture limit is shrunk to it, with a
  notice; it is not refused** (call 1). Why: a stitched panorama over 16384 px
  that cannot be opened at all is worse than one shown a little smaller. The
  shrink is a Triangle resize in the file's own depth, on the decode thread
  (not the render thread); the file's own size is still reported, so a crop
  stays in the file's coordinates; and the stats line at the foot of the
  Develop panel says "shown at 16384 px, the GPU limit". A raw wider than the
  limit is still refused (`Open failed: … is too wide for this GPU`): a Bayer
  plane cannot be resampled. Reverse (refuse instead): in `decode_rgb_image`
  (`crates/pipeline/src/lib.rs`) replace the `resize_exact` block with
  `bail!("{full_w}x{full_h} is too wide for this GPU (limit {max_side})")`;
  delete `shrink_notice` and `OpenResult.notice` in
  `app/src-tauri/src/main.rs` and the `res.notice` line in `loadDevelopPhoto`
  (`ui/library.js`); fix the shrink sentences in `docs/app.md` (Non-raw files)
  and `docs/architecture/pipeline.md`; drop the shrink assertions in
  `the_decode_keeps_the_depth_and_shrinks_to_fit` and
  `a_non_raw_wider_than_the_gpu_opens_without_losing_the_viewport`, and the
  test `only_a_shrunk_non_raw_gets_a_notice`.
- **Every non-raw is taken as sRGB: embedded colour profiles (ICC) are
  ignored, and a float TIFF is clamped to 0..1** (call 2). Why: honouring a
  profile needs a colour-management crate and is a feature of its own, not
  started; real 16-bit TIFF exports are often ProPhoto or AdobeRGB and will
  look desaturated until then (an 8-bit file always did). Clamping opens an
  HDR float TIFF, with whatever is above 1.0 lost, rather than refusing it.
  Reverse (refuse float files): in `decode_rgb_image`, bail on the float
  colour types (`Rgb32F`, `Rgba32F`) before the `into_rgba16()` branch, which
  is what clamps them; and drop "a float TIFF is clamped to 0..1" from
  `docs/app.md` (Non-raw files) and the `Samples::Rgba16` doc.
- **Size caps on a non-raw decode** (the numbers are the builder's, not
  JW's). A file whose header says it would decode to over 1 GiB (width x
  height x the bytes a pixel of its colour type) is refused ("40000x40000 is
  too large to open"), and the codecs run under an allocation limit of 1.5 GiB,
  half as much again, for what they hold beside the pixels (a PNG's inflated
  profile, a TIFF strip). Why: the `image` crate's default limit (512 MiB)
  would refuse a big panorama before our own check could say why, and no limit
  would let a poisoned file allocate until the process aborts, which
  `catch_unwind` cannot catch. 1 GiB holds a 45 MP 16-bit TIFF (360 MB) with
  room to spare. Reverse: change `Viewport::MAX_DECODE_BYTES`
  (`crates/pipeline/src/lib.rs`); the half-again is in `open_decoder`.

## 2026-09-12 - import: size and header at once, the verify as a background job (todos 2, for JW)

Todo #558, the backend and the Import screen that follows it. JW's words:
verify by size and header at once during the import; the full re-read becomes
a setting that runs after the import as a background job. The calls below are
the builder's, except the two marked DECIDED (JW has ruled).

- **The header check accepts what it cannot judge.** A movie (mp4, mov) may
  begin with any box whose 4-byte type is printable ASCII and whose size fits
  (`ftyp`, `wide`, `free`, `uuid`, `junk`, ...); a zeroed or garbage header is
  refused. Only a CR3 must begin with `ftyp` (the plan said `ftyp` for all
  three). A `3fr` or `iiq` is checked for its byte-order mark only; an `rw2`
  for its magic and that its first IFD offset is inside the file. The other
  TIFF-based raws and tif have the header and the first IFD checked (its
  offset, and its entry table inside the file); from the second IFD on, a
  pointer or table that leaves the file ends the walk and the file is
  accepted, though a chain that loops back is still refused. Why: a valid
  photo refused is worse than a damaged one missed; some readers tolerate a
  bad later pointer; a copy cut short is already caught by the size check, and
  a source cut short is the card file's own problem (DECIDED, next bullet); and
  most of these formats have no sample in the library to prove a stricter
  rule. Run read-only over all 31,985 files of the library on E:
  (`cargo run -p storylight-ingest --example copycheck_sweep -- E:/Photography
  100000`, 2026-09-12), with the rules above:

  | extension | files | checked | refused |
  |---|---|---|---|
  | cr3 | 18,433 | 18,433 | 5 |
  | cr2 | 3,353 | 3,353 | 0 |
  | jpg | 1,972 | 1,972 | 0 |
  | dng | 153 | 153 | 0 |
  | mov | 13 | 13 | 0 |
  | mp4 | 11 | 11 | 0 |
  | no header rule (xmp 5,983, on1 2,062, and one each of onphoto, ctg, txt, 735, 736) | 8,050 | 8,050 | 0 |

  The five refused CR3s: `_card-backup-2026-08-29\101CANON\_T1A8573.CR3` (a
  zeroed header) and, in `_check-for-originals`, `_T1A1179.CR3`,
  `_T1A1194.CR3`, `_T1A1239.CR3` and `_T1A1251.CR3` (each has a box that claims
  more bytes than the file holds: cut short). **No real file exists in the
  library for these extensions, so their rules are tested on built samples
  only:** nef, nrw, arw, srf, sr2, srw, pef, tif, tiff, 3fr, iiq, orf, rw2,
  raf, jpeg (only `.jpg` occurs), png and avi. All 24 real movies pass, and
  the old list of seven first boxes accepted them too, so the uuid-first mp4
  and the later-IFD cases are tested on built samples only. Reverse: the match
  arms and `check_bmff` / `check_tiff` in `crates/ingest/src/copycheck.rs`.
- **DECIDED by JW (item 106, 2026-09-12, option b; his words: "Interesting.
  Sure."): a card file that is itself broken (0 bytes, or the last frame cut
  short when the card was pulled early or the battery died) is copied exactly
  as it is, and shown as a warning.** The rest of the event stays verified and
  Delete from card still works. The question was (a) refuse such a file, which
  traps the event in "Finish import" (`importUnfinished` in `ui/main.js`: fewer
  files recorded than the event holds, so it can never succeed) and withholds
  Delete from card for every other file in it, or (b) copy it faithfully and
  warn. Built (b), in `import_group_via` (`crates/ingest/src/lib.rs`): when a
  staged copy has the right length and fails the header rule
  (`copycheck::CopyFault::Header`), the card's own file is read, read-only, with
  `copycheck::check_header`; if it fails with the same reason text, the copy is
  published as it is, its hash is kept in `copied_files` (so the verify hashes
  it like any fresh copy) and it is named in the new `ImportOutcome.warnings`,
  one sentence per file: the file, and what is wrong with the card's own copy.
  It counts in `copied`, is never in `failures` and does not stop `verified`,
  so the record verifies by the usual rule, Finish import has nothing left to
  copy, and Delete from card is offered. The delete itself is unchanged
  (`delete_verified_from_card` still removes a card file only once a file with
  its size and blake3 is found at the destination; tested for a warned file).
  Still failures: a wrong size (`CopyFault::Size`), a copy whose header fails
  while the card's file passes (the copy is damaged), and a copy whose header
  fails differently from the card file's. Tests in `crates/ingest/src/lib.rs`:
  `a_broken_card_file_is_copied_as_it_is_and_warned_about`,
  `a_broken_card_file_whose_copy_is_damaged_further_is_still_a_failure`,
  `a_warned_file_is_deleted_from_the_card_only_after_its_copy_hashes_identical`;
  in `app/src-tauri/src/ingest_cmds.rs`:
  `a_broken_card_file_is_warned_about_and_the_event_still_verifies`. What stays:
  the header rule runs only on a fresh copy, never on a file found already at
  the destination (that one had both sides hashed whole, so no warning is
  raised for it on a second import), and the broken file now sits in the
  library folder at its own name, as it does on the card. The done card shows
  `warnings` in amber, one line per file (the first three, then "and N more").
  Whether broken card files really occur is not shown: the 5 broken CR3s of the
  sweep above were found in the library, not on a card (one in a `_card-backup`
  folder, four in `_check-for-originals`), and the four cut-short ones could be
  leftovers of the old aborted-copy bug (the 110 empty `_T1A83xx.CR3` stubs
  that the `copy_to_temp` doc comment names). Reverse (a): in `import_group_via`
  drop the `Err(copycheck::CopyFault::Header(why)) if ...` arm of the
  `copycheck::check_copy` match, so a header fault is a failure again, remove
  `ImportOutcome.warnings` and `copycheck::check_header`, turn the three
  crate tests above into the failure each expects (the first used to be
  `a_zero_byte_card_file_fails_the_header_check`), and word the failure so the
  done card says the card's own file is broken and stop `importUnfinished`
  offering "Finish import" for it.
- **DECIDED by JW (item 107, 2026-09-12, option a; his words: "Yes, offer
  it." after the Code Reviewer explained that the confirm dialog stays the
  same and the button re-hashes every file before deleting): with the setting
  off, an import that finds every file already there is verified, and offers
  Delete from card.** Built: the rule is
  `verified: failures.is_empty() && fresh_read` in `import_group_via`
  (`crates/ingest/src/lib.rs`), where `fresh_read` is true when no file was
  freshly copied, or when `verify` ran and hashed at least one of the fresh
  copies. Why: a file found at the destination had both sides hashed during
  the import (`slot_status`), so it needs no verify of its own, and that does
  not depend on the setting. The old rule
  (`verify && all_verified && failures.is_empty()`) was never true with the
  setting off, so this widens when Delete from card is offered: with the
  setting off, re-importing an event whose files are all there (the Import
  screen's Verify and Finish import buttons do exactly that) gives a verified
  record and offers it; fresh copies stay unverified, so a first import with
  the setting off does not. It changes only WHEN Delete from card is offered,
  never what gets deleted: the confirm dialog is unchanged, and the delete
  itself (`ingest_delete_from_card`, which calls `delete_verified_from_card`)
  hashes every card file again against its copy (size and blake3,
  `slot_status` Match) before removing it, and keeps any file that has no copy
  at the destination. The tests that pin it:
  `copies_keep_the_hash_and_verified_follows_whether_the_verify_ran` in
  `crates/ingest/src/lib.rs` (a second import of everything already there is
  verified with `verify = false`) and `no_job_when_nothing_was_copied` in
  `app/src-tauri/src/ingest_cmds.rs` (that record is stored verified, and no
  verify job starts). Reverse: in `finish_import`
  (`app/src-tauri/src/ingest_cmds.rs`) store
  `outcome.verified && verify_after_copy`, add a setting-off case with every
  file found there to `verify_tests` in that file, and leave the crate's rule
  alone: the app passes `verify = false` to `import_group` always, so putting
  `verify` into the rule would leave every app import unverified.
- **A copy that fails the verify is reported, never moved or deleted** (the
  background job, and `import_group(verify: true)`). The record stays
  unverified, the log names the files, and `ingest://verified` carries them.
  The Import screen shows them: the done card lists them in red ("N copies
  failed verification: names") with a Copy again button, which is the finish
  path (`runImport` into the same folder: both sides are hashed, and because
  nothing is overwritten a file that differs gets a numbered copy,
  `IMG_0001-2.CR3`), and the event's row reads "Imported, NOT verified" with
  a Verify button that does the same. Copy again is offered for the primary
  import only: pointing the finish path at an extra copy's folder would
  rewrite the primary record's destination. Reverse: drop `data-done="again"`
  and `data-act="verify"` from `ui/main.js` (`showDone`, `groupHtml`).
- **A fresh copy that is gone when the verify reaches it is not a bad copy.**
  `verify_copies` lists it in `VerifyReport.moved` (not in `bad`); it is not
  checked, does not fail the verify, and does not keep the record from being
  marked verified as long as at least one copy was checked. The log says
  "moved or removed since the copy, not checked", and `ingest://verified`
  carries `moved`. A copy that is there and differs, or cannot be read, is
  still bad. When every copy is gone (the library drive unplugged, the folder
  renamed, the whole event moved) nothing was read, so `checked` is 0 and the
  record stays unverified: a verified badge would claim a read that did not
  happen (`may_mark_verified` and `import_group_via` both require a copy
  hashed). Why: the job can wait a long time
  at red, and the import-flow plan invites working in the collection at once,
  so Move to new collection (which removes its sources) or recycling an
  undecodable file can land in the window, and one such move would leave the
  whole event unverified, with a log that says the copies "are not what came
  off the card" for a file that is not there. It is safe because
  `delete_verified_from_card` hashes every card file against its copy again
  and keeps any file with no copy at the destination. Reverse: return
  `Verdict::Bad` for a missing file in `verify_copy`
  (`crates/ingest/src/lib.rs`); to mark a verify that read nothing, drop
  `report.checked > 0` from `may_mark_verified`
  (`app/src-tauri/src/ingest_cmds.rs`) and `fresh_read` from the rule in
  `import_group_via`.
- **`bytes_verified` counts only bytes whose hash was compared:** a file found
  already at the destination (both sides hashed) and, with `verify`, each
  fresh copy as the verify pass reaches it. The size-and-header check adds
  nothing; a fresh copy shows as copied (`bytes_done`). The app imports with
  `verify = false`, so the Import screen's "verified X of Y" covers only files
  found already there until the background job reports. Why: audit IMP-15
  (the second bar and "verified X of Y" claimed a verification that had not
  happened). Reverse: add `shot.size` to `bytes_verified` in the
  `Ok(Some(fresh))` arm of `import_group_via`.
- **The verify job also runs when other files of the import failed,** and then
  never marks the record verified (`VerifyJob.had_failures`); it still logs and
  reports a bad copy. Why: the todo's step 3 makes no exception for failures,
  and an event with one failed file would otherwise never get its other copies
  hashed in the background. Reverse: add `&& outcome.failures.is_empty()` to
  the job condition in `finish_import` (`app/src-tauri/src/ingest_cmds.rs`).
- **The verify marks the record with one conditional UPDATE,**
  `Catalog::import_mark_verified(key, destination, imported_at)`: it sets
  `verified=1` where the key, destination and finish time still match, the
  finish time is not empty and the flag is not already set, and says whether a
  row changed. Why: the verify holds no import key, so reading the row and
  writing all of it back could lose a write that landed in between (an extra
  copy's, a new import's `started` write) or lose the mark itself. What stays:
  the finish time is a text stamp to the second, so two imports of one event to
  one destination that finish in the same second look like the same record to
  it; an extra copy's `finish_import` and `ingest_relink` are still a read and
  a whole-row write. Reverse: read with `import_get`, test the record in the
  app and `import_put` it, as the first version did.
- **The `verify` job is an `Io` chore,** as the plan said, so like the other
  chores it waits while the storage score or the memory score is red, and the
  record stays unverified until that clears. The storage score is the free
  space of the drive the catalog and caches live on (`health::init`'s working
  path in `main.rs`), not of the library drive the verify reads, and reading a
  file needs no free space, so a nearly full catalog drive holds the verify up
  for no reason. Reverse: pass another `Resource` or `Class` in
  `start_verify` (`app/src-tauri/src/ingest_cmds.rs`).
- **The verify hashes on a thread of its own at the lowest OS priority.**
  `start_verify` hashes through `verify_job_copies`, which runs
  `ing::verify_copies` through `on_lowest_priority_thread`
  (`app/src-tauri/src/ingest_cmds.rs`): a plain `std::thread::scope` thread
  whose first act is `storylight_library::lowest_current_thread_priority()`
  (made `pub` for this; it was `pub(crate)`), the call the library's chore
  pools make for their workers. Why: the Verify setting's help text says the
  re-read "runs in the background at low priority", and on an 86 GB shoot it is
  minutes of single-core blake3, which on the tokio blocking-pool thread at
  normal priority would compete with the user culling; every other chore
  already runs on the library's lowest-priority pools. The lowering ends with
  the thread, so no pooled blocking thread is left lowered. It lowers CPU
  scheduling only, as for the other chores: the disk reads keep normal I/O
  priority. Windows only; elsewhere the call does nothing. The test
  `the_verify_chore_hashes_every_file_on_a_thread_of_its_own_at_the_lowest_priority`
  calls `verify_job_copies` and sees each file hashed on a thread that is not
  the caller's, at the lowest priority. Reverse: call `ing::verify_copies`
  directly in `verify_job_copies` (that test then fails) and make
  `lowest_current_thread_priority` `pub(crate)` again.
- **The Import screen follows the verify** (`ui/main.js`; the words are in
  @docs/app.md, Import). The builder's calls: (1) the verify's per-file
  progress was only in the Tasks pill, which knows no event, so the chore
  emits `ingest://verify-progress`, and it carries `destination` too, so the
  verify of an extra copy cannot move the line of the primary's card; (2) when
  `ingest://verified` arrives the screen reads the event's record again with
  `ingest_scan`, the only command that returns it, which rescans the card
  (async, and the scan reads file times, not pictures); (3) **Copy again** is
  offered on the primary import's card only: the finish path rewrites the
  record's destination, so aimed at an extra copy's folder it would point the
  primary record there, and an extra copy's bad files can be fixed by Make
  another copy into the same folder; (4) the row's **Verify** shows for every
  finished, complete, unverified record that has no verify running here, not
  only after a bad copy; (5) a verify task that panics emits no event (the log
  says so), so the row would say "Copied, verifying…" until the page is
  reloaded; not handled. Not built: a per-photo "not verified"
  badge in the Library grid, which needs a catalog flag (a separate todo).
  Reverse: remove the two listeners, `verifies`, `doneCards`, `refreshImported`
  and `repaintEvent` from `ui/main.js` and let `showDone` read
  `outcome.verified` again.
- **New public names, for JW to confirm** (he has already named the setting,
  `verify_after_copy`, and the on-screen words, "verifying file"): the module
  `copycheck` with `check_copy`, `check_header` and `CopyFault`; `CopiedFile`;
  `ImportOutcome.copied_files` and `ImportOutcome.warnings`; `VerifyReport` (`checked`, `bad`, `moved`), `BadCopy` and `verify_copies`;
  `Catalog::import_mark_verified`; the events `ingest://verified` (`key`,
  `destination`, `ok`, `checked`, `bad`, `moved`) and
  `ingest://verify-progress` (`key`, `destination`, `done`, `total`,
  `current`); the task kind `verify`, with the label "Verifying <event>"; on
  the Import screen, the words "Copied", "Copied, verifying…", "Copied, not
  verified", "Copy again" and "Verify" (the done card's headline, the row's
  badge and two buttons; "Imported and verified", "Imported & verified",
  "Imported with problems" and "Imported, NOT verified" were already there).
  Reverse: rename them in `crates/ingest`, `crates/catalog`,
  `app/src-tauri/src/ingest_cmds.rs`, `ui/main.js` and the docs that name them
  (@docs/app.md, @docs/architecture/ingest.md, @docs/design/import-flow.md).
- **#559 I1: an import answers at once and ends with `ingest://done`** (Dev-3,
  2026-09-13; the plan is docs/design/import-flow.md v1.5, the split was
  decided with the Code Reviewer). `ingest_import` for a primary import creates
  the folder, writes the record as started and adds the collection before the
  first byte, then returns `{destination}` while the copy goes on; the outcome
  (`outcome` and `record`, or `error`) reaches the Import screen as the new event
  `ingest://done`. An extra copy keeps the awaited reply and makes no
  collection. **Why:** the Library has to open on the collection while the copy
  runs, which cannot wait for the command to end. **Costs:** the done card now
  depends on an event: a page reloaded mid-import misses it (the card is rebuilt
  by the next card scan; "already importing" resumes as before). **Reverse:**
  make `ingest_import` await `run_import` again and return its `ImportResult`
  (the `started` branch of `runImport` in `ui/main.js` and the `ingest://done`
  listener go with it). **Names for JW to confirm** (only `photo.added` and
  "importing N of M" were named): the event `ingest://done`; `Catalog::photo_add`;
  `ing::Landed` and `ing::import_group_landing`; the module `landing` with
  `Batcher`; the UI functions `markImporting` and `importEnded`; the constants
  `ARRIVE_FIRST_PASS_AT` (10) and `ARRIVE_REGROUP_EVERY_MS` (2000).
