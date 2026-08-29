# TODO — moved

The todo list is no longer in this file. Since 2026-08-29 it lives in
Storylight's **dev store** (JW's decision), reached through the `dev_` MCP
tools, which the running app lists while **Developer mode** is on (Settings >
Advanced). The numbers are the same ones this file used: #164 is still the
focus map, and new todos continue from the highest number.

| To | Call |
|---|---|
| List what is open or claimed | `dev_list_todo` (`status`: active (default), open, claimed, done, dropped, all; `query` searches the text) |
| Read one, with its claims | `dev_list_todo {"id": 164}` |
| Add one | `dev_add_todo {"text": "Title line\n\ndetail...", "section": "MCP"}` |
| Edit or drop one | `dev_update_todo {"id": 164, "text": ...}` / `{"id": 164, "drop": true}` |
| Claim one to work on | `dev_create_claim` (CONTRIBUTING section 2) |
| **Export** the whole list as markdown | `dev_list_todo {"status": "all", "format": "markdown"}`, then save the text |

A todo's status comes from its claims: **open** (no active claim), **claimed**,
**done** (a claim finished `done`), or **dropped**.

If your Claude session started before dev mode was turned on, its tool list
has no `dev_` tools; the relay's command line reaches them anyway, from the
main checkout:

```
target/debug/storylight-mcp.exe call dev_list_todo
target/debug/storylight-mcp.exe call dev_add_todo '{"text":"..."}'
```

**Until the store exists** (it is created, and the old list imported into it,
by the first `dev_` call to an app built from 2026-08-29 or later with dev
mode on), the import source @docs/old/TODO-2026-08-29.md is still the list:
an edit there is imported. Once `dev_list_todo` answers, edit todos only with
the tools; the file is ignored from then on.

The data is in `storylight-dev.sqlite` in the repo's `.git` folder
(`C:\Users\jw\storylight\.git\` on JW's machine), not in the photo catalog. The
last version of this file, full text, is @docs/old/TODO-2026-08-29.md (frozen;
the app imported it). The planned mutations refactor that used to sit at the
top of this file is @docs/design/mutations-refactor.md.
