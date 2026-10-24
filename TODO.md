# TODO — moved

The todo list is no longer in this file. Since 2026-08-29 it lives in
Storylight's **dev store** (JW's decision), reached through the dev tools: the
separate MCP server `storylight-dev` (registered in the repo's `.mcp.json`),
which works with the app closed (CONTRIBUTING section 2). The numbers are the same ones this file used: #164 is still the
focus map, and new todos continue from the highest number. Docs cite a todo as "todo #N" (read it with `todo_list {"id": N}`), never as a
link into this file.

| To | Call |
|---|---|
| List what is open or claimed | `todo_list` (`status`: active (default), open, claimed, done, dropped, all; `query` searches the text) |
| Read one, with its claims | `todo_list {"id": 164}` |
| Add one | `todo_add {"text": "Title line\n\ndetail...", "section": "MCP"}` |
| Edit or drop one | `todo_set {"id": 164, "text": ...}` / `{"id": 164, "drop": true}` |
| Claim one to work on | `claim_add` (CONTRIBUTING section 2) |
| **Export** the whole list as markdown | `todo_list {"status": "all", "format": "markdown"}`, then save the text |

A todo's status comes from its claims: **open** (no active claim), **claimed**,
**done** (a claim finished `done`), or **dropped**.

If your Claude session started before `storylight-dev` was registered or
installed, its tool list has no dev tools until it restarts; the program itself
answers on stdin if you need it sooner (`target/debug/storylight-dev-mcp.exe
--help`).

The store was created on 2026-08-30 from the list as it stood at 53fc4a2, and
@docs/old/TODO-2026-08-29.md was imported into it once. That file is read-only
history now: **editing it changes nothing**. Edit todos only with the tools.

The data is in `storylight-dev.sqlite` in the repo's `.git` folder
(`C:\Users\jw\storylight\.git\` on JW's machine), not in the photo catalog. The
last version of this file, full text, is @docs/old/TODO-2026-08-29.md (frozen;
the app imported it). The planned mutations refactor is @docs/design/mutations-refactor.md.
