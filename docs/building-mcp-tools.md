# Building MCP tools

For a session **adding or changing** Storylight's MCP tools. If you are *using*
the tools to work on photos, you want the `storylight` skill instead
(`skills/storylight/SKILL.md`, installed to `~/.claude/skills/` by the app's
"Set up Storylight for Claude Code" button). The two are deliberately separate
(TODO #157) so neither audience loads the other's notes.

Conventions (naming, uuids; slow work: see the checklist) are in @README.md
"MCP surface conventions". The architecture — server hosted in the running app,
the `storylight-mcp` relay pumping stdio to its named pipe, never a second copy
of the app — is in @app/src-tauri/src/mcp.rs's module docs and
@crates/mcp-proxy/src/main.rs.

## Where a tool lives

Two places, both required (and a third if the tool decodes pictures):

1. **The definition** — name, description, `inputSchema` — is an entry in
   @crates/mcp-proxy/tools.json. That file is the only copy: the app's `tools()`
   parses it and the relay compiles it in as its while-the-app-is-down fallback,
   so they cannot drift. The description *is* the documentation the calling
   model reads; say what it returns, what it costs, and when to use it instead
   of its neighbours.
2. **The handler** — a `fn my_tool(cat: &Catalog, …) -> Result<Value, String>`
   in @app/src-tauri/src/mcp.rs, and an arm in `respond`'s `tools/call` match
   that pulls arguments with the `text` / `int` / `strings` closures. The test
   `every_listed_tool_is_dispatched` fails if a listed tool has no arm.
3. **If it decodes pictures, the heavy list.** `is_heavy` in the same file
   (@app/src-tauri/src/mcp.rs) names the tools that run one at a time across every
   connected Claude session, show in the Tasks panel and can be cancelled from it
   (principle 2; docs/old/decisions-2026-10.md, "Image-decoding MCP tools run one at a
   time"). A new tool that decodes images and is left out of that match runs
   alongside the others and can crowd JW's machine, and no test catches it. Catalog-only
   tools stay out.

**Names** are lowercase letters, digits and `_` only, at most 40 characters
(JW, 2026-08-29: clients qualify a name as `mcp__<server>__<tool>`, and Codex
caps that at 64). `every_tool_name_is_lowercase_snake_and_short` in the relay
crate checks every entry.

**A read tool must end in `_get`, `_list`, `_search` or `_render`.** The relay decides from the name whether a call may be sent again
when the connection drops before the reply: those four endings are reads and are retried; any other name, a new one included, counts
as a write and is never resent (the caller is told the change may or may not have been applied, and to check with a read). A read named
any other way is simply not retried.

**The dev tools** (`todo_list`, `claim_add`, ...) are not the app's: they are
the separate MCP server `storylight-dev` (`crates/devtools`), so they are not in
`tools.json` and the app serves none of them. A name is the noun first and the
verb last (`add`, `set` or `list`); `crates/devtools/src/serve.rs` has the check.
Their handlers and tests live in `crates/devtools`.

A handler's `Err(String)` becomes tool output with `isError: true` — the model
reads it and adapts — so write errors as instructions ("No stack with id X. Use
sheet_list."), not codes.

## Reply shapes

```rust
text_reply(String)                      // { content: [{ type: "text", text }] }
json!({ "content": [                    // text + image, as sheet_get does
    { "type": "text", "text": key },
    { "type": "image", "mimeType": "image/jpeg",
      "data": base64::engine::general_purpose::STANDARD.encode(&jpeg) } ] })
```

Keep replies compact, tabular text (`a | b | c` lines). Paging: take `limit`
or `count` plus `offset`, and say in the reply how to fetch the rest.

## The APIs you'll reach for

**Addressing** (`storylight_catalog::Catalog`, and helpers in mcp.rs)

| Call | Gives |
|---|---|
| `collection_row(cat, uuid)` / `collection_dir(cat, uuid)` (mcp.rs) | a collection's `(folder, name)` / folder |
| `collection_media(dir)` (mcp.rs) | its media files, filename order |
| `cat.collections_with_ids()` | `(uuid, path, name)` for every collection |
| `cat.stack_by_uuid(uuid)` | `Option<StackDetail>`: `uuid`, `name`, `collection_name`, `files`, `paths` |
| `cat.collection_row_for_uuid(uuid)` + `cat.stacks_with_ids(row)` | a collection's stacks: `(uuid, name, files)` |
| `cat.flags_under(dir)` | lowercased path -> flag (-1 / 0 / 1) |
| `cat.analysis_under(dir)` | `(path, exif_json, stats_json)`; `tags_of_shown(...)` (mcp.rs) derives tags for the rows shown only: a derivation also reads the frame's analysis record from disk (a stat and a parse), so never for every row under a folder |
| `cat.dims_under(dir)` | display-oriented `(width, height)` |

Paths: never lowercase or join by hand — `storylight_ingest::pathkey` has
`canon`, `join`, `parent`, `file_name`, `display` (@ARCHITECTURE.md, the
two data-loss bugs that made it). Filter media with
`storylight_ingest::is_media_path`.

**Quality** (`storylight_library`) — all read the camera's embedded preview;
sharpness is disk-cached, so a warm collection is fast and a cold frame costs
one preview decode.

| Call | Gives |
|---|---|
| `frame_issues(path)` | `Vec<Issue { kind, score, detail }>`; **acceptability** = min score, 4.0 if none |
| `rank_breakdown(path)` | `(sharp, exposure, contrast, colour, rank)` — four 0..1 sub-scores + the 0..4 `rank_score` |
| `assess_sharpness(path)` | `Option<Sharpness { overall, best_region }>` (raw variance of Laplacian; uncached) |
| `storylight_grade::letter(points)` / `grade_histogram(label, &scores)` (mcp.rs) | the report-card letter of a 0..4 score (the one rule, in `crates/grade`), and an A..F text histogram |

Acceptability answers "is it usable?"; `rank_score` answers "which is best?" —
don't collapse them (@docs/design/best-of-stack.md).

**Images**

| Call | Gives |
|---|---|
| `storylight_ingest::thumbnail_jpeg(path, max_px)` | oriented JPEG bytes: a JPEG the camera embedded in the raw (a CR3 at up to 1620 px reads its ~1620 px PRVW JPEG, anything else the full-size preview; a raw without one fails; nothing is demosaiced) or a JPEG/PNG/TIFF itself, shrunk to `max_px` on the long edge and never enlarged (a smaller source comes back at its own size); no Develop edits or crop applied (what `frame_render` writes) |
| `storylight_ingest::thumbnail_cached(path, max_px)` | the same through the on-disk thumbnail cache |
| `storylight_library::sheet::{frames_from_paths, default_cols, render}` | a numbered contact sheet: `Sheet { jpeg, cols, rows, index, undecodable }` |

**Writes.** A tool that changes the user's library is a different kind of
thing from a read: it never writes the catalog itself. It sends a bus request
with `bus_request(TOPIC, payload)` (mcp.rs) to the command's receiver in
@app/src-tauri/src/commands/, with `"actor": "assistant"` in the payload (and a
`seq` where steps chain, as `photo_flag_set` does), so the change gets its
history entry, its facts and the XMP drain like the user's own. Each call is its own history step
(`SeqId::or_new` is carried and echoed; it does not group undo). A new kind of write needs a new
receiver in `commands/` and a row in the command registry; read
@docs/design/messaging.md and @docs/design/commands-and-ops.md first. Copy
`photo_flag_set`.

## Pictures and frame choices (#1091)

- **A picture an agent gets is the photo as it is NOW.** Use `rendered::fresh_thumb` (a tile) or the `export::develop_*` functions; never `thumbnail_cached` or the camera's embedded JPEG. A frame that can't be drawn is named with its reason and no picture is given. Take an `original: true` param when the tool returns pictures: `rendered::original_thumb` / `develop_photo_as(.., false)` / `develop_crop(.., original)` (an empty edit through the normal path).
- **A tool that chooses frames takes `filter`**, the Filter card's value (`filter_arg` in mcp.rs, `storylight_library::filter`). Do not write another flag or shortlist test. A new kind of filter goes into `filter.rs`, `ui/frame-flags.js` and `crates/library/filter_cases.json` in one change.

## Trying a tool you just added

Your session's MCP tool list was fixed when it started, so a tool you add
won't appear in it. Build in your worktree through the build script, under a
build lease (CONTRIBUTING sections 0 to 2: never a bare `cargo`, and `-j 2` is
already set in `.cargo/config.toml`). The new exe is in YOUR worktree
(`<worktree>	arget\debug\storylight.exe`), not in the main checkout JW runs, and
only one instance of the app runs at a time: ask JW to close his app and start
yours, never on a branch with an unlanded schema migration (it upgrades JW's catalog,
and main then refuses to open it; CONTRIBUTING section 4). Start it from JW's side, not
an agent shell, which sees a different `%APPDATA%`
(@docs/incident-2026-08-08-appdata-and-review.md). Then call the tool with THAT
worktree's own relay, not the main checkout's `storylight-mcp.exe` (every open
session's relay locks that one):

```
<worktree>	arget\debug\storylight-mcp.exe list
<worktree>	arget\debug\storylight-mcp.exe call sheet_get '{"collection_id":"<uuid>","stride":20}'
```

`call` prints the text blocks and saves images to temp files (open them with
Read to see them); exit 1 = tool error, 3 = app not running. `list <tool>` prints a tool's full description and arguments. `list` shows *this binary's*
`tools.json`, which can differ from a running app built from another commit.

## Checklist for a new tool

- [ ] Entry in `tools.json`, `verb_noun` name, description written for the
      calling model (returns / costs / when to use).
      A read ends in `_get`, `_list`, `_search` or `_render`, or the relay will not retry it.
- [ ] Handler + `tools/call` arm; errors read as instructions.
- [ ] Addresses resources by uuid + filename, never rowid or raw path.
- [ ] Decodes pictures? Add its name to `is_heavy` in `mcp.rs`.
- [ ] Slow (seconds+)? Say so in the description and keep each call bounded
      (paging, a limit, a sample). A task resource for minutes-long work is the
      convention, but no MCP task surface exists yet (`list_tasks` and
      `cancel_task` are not tools): todo #58 builds it.
- [ ] Tests, through `scripts	est.ps1` under a build lease: `-p storylight mcp`
      and `-p storylight-mcp`.
- [ ] Smoke-tested with `storylight-mcp call` against a running build.
- [ ] Tool table in `skills/storylight/SKILL.md` updated if a user of the
      tools needs to know; @docs/app.md's MCP paragraph if it's a new capability.

## Places on a photo (#1093)

An agent gives and gets every place in ONE unit: **long-edge proportions** of the full-size, upright, uncropped photo. The photo's LONG side is 1.0 and
the short side is its fraction (a 3:2 landscape: x 0 to 1, y 0 to 0.666667), from the top-left; a size is in the same unit, so a circle is `rx = ry`.
Inside the app the core stays in full-size pixels and the stored edit in percent: the conversion is done at the MCP edge only, in `units.rs`, and a
tool that takes or returns a place calls it there and nowhere else. A tool that adds a place (a property named x, y, box, points, crop_* and the like)
must be added to the list in the test `every_place_an_agent_gives_goes_through_units_rs_and_says_the_unit`, and its description says the unit in the
same words as every other. Every reply that carries places names the frame ("frame 1.000000 x 0.666667, landscape"), an out-of-bounds value is refused with the
bounds named, and a shape edit echoes where it landed in this unit and in pixels. The crop is one `crop_box` [x1, y1, x2, y2], never four insets.
