# Naming

How things in Storylight get their names, and the names JW has already ruled
on. Read this before proposing a name. The detailed conventions for command
ids and MCP tools stay where they are enforced
(docs/design/commands-and-ops.md §3.3a, README "MCP"); this page links to them
rather than repeating them.

## 1. JW names things

JW, 2026-09-06: "I want to be most involved in naming things ... Names
matter." (CONTRIBUTING §1, "Builder and Code Reviewer".)

A new user-visible name, or a new public name in the code (a type, function,
command, tool, setting, message topic), goes to JW as a question before it is
built: one question at a time, with a number from the Code Reviewer, a line on
what the thing does, and the grep result (below). Until he answers, use a
working name and say it is one. When JW asks for options, give them, each
with the grep result and a recommendation; otherwise ask what he wants to call
it.

## 2. One word, one concept

JW, 2026-09-12, after "event" meant both a shoot on the card (Import) and a
stamped moment in the timing plan: "Using the same name twice is bad." and
"you can see why I like unique names. You weren't sure what I meant."

- **Grep first.** Before proposing a name, search the repo, the plan docs and
  the Claude-facing text (skills, `tools.json`) for it. Say "not taken: grep
  shows no other use", or name the collision.
- **On a collision, three plays** (JW's words, 2026-09-12): rename the new
  thing; "sometimes renaming the other thing"; or "RARELY leaving both" when
  they cannot be confused (his example: `table_a.status` and
  `table_b.status`). Say which play and why.
- **Reuse before inventing.** If the concept already has a name, use it.
  Example (2026-09-12): a builder proposed `FrameMeasure` for one frame's
  measurement; `analysis::Measured` already was that, so it was made public
  instead of adding a second word.

## 3. Find out which word is actually ambiguous (the dev / debug example)

When two things share a word, don't assume the newer one is the problem.

JW asked (2026-09-13): "Is calling it dev mode ambiguous? In rails dev
(development) is also an environment." In the code, "dev" meant three things:
the **Developer mode** setting (Settings > Advanced; it shows the `<dev>` tab),
the **dev build** (Cargo's default profile, the unoptimised build JW runs), and
the **dev tools** (the `storylight-dev` MCP server the Claude sessions use).
The first answer was to rename the setting. JW looked again: "So dev_mode
turns on dev_tools in the dev build. I imagine it turns them on in the non-dev
build also? Seems like 'dev build' is the ambiguous one". He was right: the
setting is stored in the catalog and works in any build, so it was never tied
to the build. Cargo names the profile `dev`, but writes its output to
`target\debug`, and "debug build" is the common term. So the setting keeps
its name and the build gets the other word. JW's reason, in his words: "the
primary ambiguity (from my perspective) is simply that development mode could
be used in a production build AND a debug build. So calling the build 'dev'
makes me think that's the only place you could use dev mode."

**Ruling (JW, item 137, 2026-09-13: "ok, debug it is"):** the build is the
**debug build** in docs, code comments and conversation (JW's exe is
`target\debug\storylight.exe`); **Developer mode** stays the setting's name;
"dev" alone is only Cargo's profile name and the dev tools' server name.

The lesson: list every meaning of the word, ask which one has a better word
available, and rename that one, which is not always the newest.

## 4. Conventions in the code

- **Commands** (the registry, the bus request topics): `resource[.property].verb`,
  noun first, the verb always present and from a fixed list. docs/design/
  commands-and-ops.md §3.3a, enforced by a test.
- **MCP tools** (the app's): the command id with `.` -> `_`, noun first, verb
  last (`frame_list`, `photo_flag_set`). README "MCP".
- **Dev tools** (`storylight-dev`): noun first, verb last, the verb `add`, `set`
  or `list`, no prefix (JW, 2026-09-06: "yes consistency"). CONTRIBUTING §2;
  `crates/devtools/src/serve.rs` tests the shape.
- **Facts on the bus** are named for what happened, past tense
  (`photo.added`). docs/design/messaging.md.
- **Rust functions and types** follow Rust's own conventions; the noun-first
  rule does not apply to them (item 135). The one-word-one-concept rule
  does.

## 5. Rulings so far

| Name | For | JW's ruling |
|---|---|---|
| **debug build** | the unoptimised build (Cargo profile `dev`) | item 137, 2026-09-13 (§3) |
| **Developer mode** | the setting that shows the `<dev>` tab (and, with #586, the build in the title bar) | kept, item 137 |
| **Winnow**, `/winnow` | the view of a stack's frames side by side, in pages, with hold-to-zoom (#579) | item 128, 2026-09-12: "ok go for it". "Survey is actually a terrible name for this... that's Lightroom's word"; "pick" and "cull" ruled out (they clash with the flag and the culling workflow) |
| `/survey` | an alias of `/winnow` in the palette's word table, never a second command | item 128: "it's a non-terrible alias for LR users". The Claude-facing text that used "survey" as a verb for sampling a shoot is reworded in the same change (compare-view.md §3.3a) |
| `photo.added` | the fact for a file that landed during an import | item 101 |
| "importing 412 of 1797" | the collection header during an import | item 102 |
| "verifying file" | the import's verify step | item 103 |
| `verify_after_copy` | the setting key for verifying an import | item 104 |
| `throttle_for_job` / `throttle_for_item` | the health throttle per job and per item (`throttle_for` renamed) | item 80, 2026-09-12 |
| `scan_files`, `fingerprint_frame`, `ScanBuffer::push`, `WorkQueue::set_collection_hold` | Rust functions in the scan and the work queue | item 135: kept as they are. The noun-first rule covers commands, tools and bus topics, not Rust functions |
| `thumbnail_cache_carry`, `carry_caches` | carrying a photo's thumbnails and caches along when it moves to a new collection | item 136: "sure" ("carry" is the exact word; "move" was the alternative) |
| noun-first MCP tool names | `frame_list`, `photo_flag_set`, ... (the old `list_frames`, `update_frame` retired) | commands-and-ops.md §3.3a, 2026-09-05 |

Answers not repeated here live in todo #537 (and the question store,
`question_list`, once it reaches every session).

## 6. Open

- **pile and stack.** The code and some screens say *pile* (`pile.set`, the
  collection header's "215 piles"); the drawer and the tooltips say *stack*
  ("Close the stack"). One concept, two words. Not yet put to JW.
- **Winnow's key** (item 127; recommendation N, Lightroom's key for its
  similar view), "page", and the pass-2 button's label.
