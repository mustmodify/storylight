# Building MCP tools

For a session **adding or changing** Storylight's MCP tools. If you are *using*
the tools to work on photos, you want the `storylight` skill instead
(`skills/storylight/SKILL.md`, installed to `~/.claude/skills/` by the app's
"Set up Storylight for Claude Code" button). The two are deliberately separate
(TODO #157) so neither audience loads the other's notes.

Conventions (naming, uuids, task resources for slow work) are in @README.md
"MCP surface conventions". The architecture — server hosted in the running app,
the `storylight-mcp` relay pumping stdio to its named pipe, never a second copy
of the app — is in @app/src-tauri/src/mcp.rs's module docs and
@crates/mcp-proxy/src/main.rs.

## Where a tool lives

Two places, both required:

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

**Names** are lowercase letters, digits and `_` only, at most 40 characters
(JW, 2026-08-29: clients qualify a name as `mcp__<server>__<tool>`, and Codex
caps that at 64). `every_tool_name_is_lowercase_snake_and_short` in the relay
crate checks every entry.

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
| `grade(score)` / `grade_histogram(label, &scores)` (mcp.rs) | the letter, and an A..F text histogram |

Acceptability answers "is it usable?"; `rank_score` answers "which is best?" —
don't collapse them (@docs/design/best-of-stack.md).

**Images**

| Call | Gives |
|---|---|
| `storylight_ingest::thumbnail_jpeg(path, max_px)` | oriented JPEG bytes: a JPEG the camera embedded in the raw (a CR3 at up to 1620 px reads its ~1620 px PRVW JPEG, anything else the full-size preview; a raw without one fails; nothing is demosaiced) or a JPEG/PNG/TIFF itself, shrunk to `max_px` on the long edge and never enlarged (a smaller source comes back at its own size); no Develop edits or crop applied (what `frame_render` writes) |
| `storylight_ingest::thumbnail_cached(path, max_px)` | the same through the on-disk thumbnail cache |
| `storylight_library::sheet::{frames_from_paths, default_cols, render}` | a numbered contact sheet: `Sheet { jpeg, cols, rows, index, undecodable }` |

**Writes.** A tool that changes the user's library is a different kind of
thing from a read: it needs attribution (`Actor::Assistant`), an origin id
(`SeqId::or_new`; today it is only carried and echoed: it does not chain writes
or group undo, each call is its own history step), and must reach
the app's live state and the XMP drain. Copy `photo_flag_set` rather than
calling a catalog write directly, and check @docs/design/task-system.md §5 and
whatever the current mutation path is (the messaging work of 2026-08-23 moves
flag writes to requests on the bus).

## Trying a tool you just added

Your session's MCP tool list was fixed when it started, so a tool you add
won't appear in it. Build, have the app restarted on the new build (by the
user — an app launched from an agent shell sees a different `%APPDATA%`,
@docs/incident-2026-08-08-appdata-and-review.md), then call it through the
relay's one-shot mode:

```
cargo build -p storylight -p storylight-mcp
target/debug/storylight-mcp.exe list
target/debug/storylight-mcp.exe call sheet_get '{"collection_id":"<uuid>","stride":20}'
```

`call` prints the text blocks and saves images to temp files (open them with
Read to see them); exit 1 = tool error, 3 = app not running. `list <tool>` prints a tool's full description and arguments. `list` shows *this binary's*
`tools.json`, which can differ from a running app built from another commit.

## Checklist for a new tool

- [ ] Entry in `tools.json`, `verb_noun` name, description written for the
      calling model (returns / costs / when to use).
- [ ] Handler + `tools/call` arm; errors read as instructions.
- [ ] Addresses resources by uuid + filename, never rowid or raw path.
- [ ] Slow (seconds+)? Say so in the description; minutes -> a task resource.
- [ ] `cargo test -p storylight mcp` and `cargo test -p storylight-mcp`.
- [ ] Smoke-tested with `storylight-mcp call` against a running build.
- [ ] Tool table in `skills/storylight/SKILL.md` updated if a user of the
      tools needs to know; @docs/app.md's MCP paragraph if it's a new capability.
