# Commands and Ops: one list of actions, one vocabulary of changes, undo by inverse

**Status:** v1.13 (2026-09-12; item 94: stack.set and stack.reset keep replying with the groupings until #45; v1.12, 2026-09-12; v1.11 plus §6 "as built": B1 landed ec4b41e with the topic rename, flag values and the fact split moved to B4, `Run::Ops` through `execute` is B6), planner, for the
Code Reviewer and then a builder. JW decided to do this on 2026-09-05 ("love it. Let's do it") after the LightCraft
comparison (@docs/design/lightcraft-comparison.md §12). Whatever UI comes
later (a palette, a menu) reads the registry as it is; nothing here is
shaped for it, and no alias layer is kept for it (JW: "don't plan around
future requirements").

## 1. In plain English

Two ideas, two names.

**An Op is a change record.** "Set the flag on photo 42 to Pick." Plain data,
no code. The catalog has a short, fixed list of Op kinds (set flag, rename,
set cover, replace these stacks, set the order, set these develop keys). The
catalog applies an Op and, as a by-product of looking at what it is replacing,
**hands back the Op that would reverse it**. That returned Op is the undo
entry. Undoing applies it and gets back *its* reverse, which is the redo
entry. Nobody writes undo code per feature any more: a new feature is
undoable the moment it can say what it wants as Ops.

**A Command is something a person or agent can ask for.** "Flag the selected
photos", "rename this stack", "nudge Exposure", "undo". Each is one row in one
Rust array (not a database; it exists only while the app runs): its name, the
words for a menu, a default shortcut, what parameters it takes, a function
that says whether it can run right now and why not, and a function that does
it by producing Ops. Everything that lets a user or an agent act — the
keyboard, MCP tools, the tests — reads that one array. One wrapper around every command does the things no caller may
forget: apply the Ops in one transaction, record the undo entry, publish the
facts the screens repaint from, reply.

Many commands produce few Op kinds. Undo lives entirely on the Op side;
shortcuts and MCP live entirely on the command side.

## 2. What we have today (and why it is close)

| Piece | Where | State |
|---|---|---|
| Change requests | `app/src-tauri/src/mutations/{flag,stack,order,name,cover,develop}.rs`, one bus request topic each (`flag/set`, `stack/update`, `stack/name`, `stack/order`, `stack/reset`, `cover/set`, `develop/set`), registered in `mutations/mod.rs::init` | each receiver reads old state, writes new, stamps `last_change`, pushes a `NewHistory { topic, changes: <JSON shaped per topic> }` row, publishes its fact |
| Undo/redo | `mutations/history.rs::step` | **one `match` on the topic with six arms** (lines 103–285), each re-implementing the same four steps: check every target's `last_change` message id (JW's rule), check the stored state still matches, write the other side, put the previous message id back, mark the row. ~30 lines per arm, copy-pasted with variations; a new change kind means a seventh arm |
| History rows | `crates/catalog` `history` table: `scope, msg_id, topic, actor, label, changes, undone` | `changes` is opaque JSON only the matching arm can read |
| Conflict rule | `last_change(path, field)` per photo/stack/collection | JW's design, kept as is |
| MCP tools | `crates/mcp-proxy/tools.json` (33 hand-written tools) + a `match name` in `mcp.rs` (~1,000 lines) | `update_frame` → `flag/set`, `update_stack` → `stack/update` by hand; the query tools (`list_frames`, `get_sheet`…) are not mutations and stay |
| Keyboard | `ui/library.js` `KEYMAP` (action → keys), `KEYMAP_LABELS`, a keymap editor, persisted overrides | the action names are UI-local; nothing on the Rust side knows them |
| Tauri commands | 39 in `main.rs::generate_handler` | mixed: queries, opens, the bus bridge |

So: Ops exist in all but name (the per-topic `changes` JSON), the "record old
state on the receiver end" rule is exactly "apply returns the inverse", and
the command list exists as three unrelated lists (bus topics, `tools.json`,
`KEYMAP`). The work is naming, generalising the six arms into one, and
generating the lists from one place.

## 3. Design

### 3.1 `Op` (in `crates/catalog/src/ops.rs`, new)

```rust
/// One change to the catalog. Applying one returns the Op that reverses it.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    SetFlag   { path: String, flag: i8 },
    SetName   { scope: String, key: String, name: Option<String>, stack: Option<(String, Option<String>)> /* the stack's uuid and its explicit name */ },
    SetCover  { collection: String, cover: Option<String> },
    SetStacks  { collection: String, stacks: Vec<StackSnap>, remove: Vec<String> /* uuids */, ungroup: Vec<String> /* files back to no entry */ },
    SetOrder  { collection: String, positions: Vec<Position> },
    SetDevelop{ path: String, keys: Map<String, Value> /* only the keys this op sets */ },
    Batch     { ops: Vec<Op> },  // a struct variant: serde cannot internally tag a newtype variant holding a sequence
}
```

These are today's six `changes` shapes with `before`/`after` split into two
Ops. `StackSnap` and `Position` already exist. Rules:

- `Op::apply(&self, tx: &CatalogTx) -> Result<Op>`: performs the change and
  returns the inverse, built from what it read before writing. `SetFlag`
  reads `flag_of`, writes, returns `SetFlag { path, flag: old }`. `SetStacks`
  snapshots the touched stacks (`stack::snaps`) and returns `SetStacks` with
  those snaps and the uuids it created in `remove`. `Batch` applies in order
  and returns the inverses **in reverse order**. An Op that changes nothing
  (flag already Pick) returns `Batch { ops: vec![] }`, the no-op, and the command
  layer records nothing (today's "pressing P on a pick records nothing").
- `Op::targets(&self) -> Vec<(String, &'static str)>`: the `(key, field)`
  pairs JW's `last_change` check runs on. Today's keys stay: the photo path
  for flags and develop, `stack::key(uuid)`, `name::key`, `order::key`,
  `cover::key`. `Batch` is the union.
- `Op::facts(&self) -> Vec<Fact>`: what to publish after it applied
  (`flag/changed {changes}`, `stack/changed {collection, cause}`,
  `develop/changed {path, edit}`, `collection/cover`). `Batch` merges by
  collection so one re-cluster publishes one `stack/changed`.
- `Op::label(&self, actor) -> String`: "Pick 3 frames", "Claude: Rename
  stack". A command may override it. **Phase B**: in Phase A the commands
  pass their label as today and `Op::label` is not built.
- No Op reads the bus, the UI, or files. Pure catalog.

The **state check** today's arms do by hand (stacks/order/name/cover must
still look as the step left them) becomes generic and free: to undo, apply
the stored inverse inside the transaction and compare *the inverse it
returns* with the stored forward Op. If they differ, something changed the
state outside the history: return `Err(Conflict)` so the transaction rolls
back, drop the entry, report — exactly today's behaviour, from one piece of
code.

**The comparison is `Op::same_effect(&self, &other) -> bool`, defined per
kind, not `==`** (review): a naive equality would raise false conflicts on
incidental differences. Per kind: `SetFlag`/`SetCover`/`SetName` compare
their fields; `SetStacks` compares the snaps as *sets* (uuid order ignored),
each snap by `(uuid, name, draft, files as a set)` and never by
`created_at` or any timestamp; `remove` as a set; `ungroup` is an
instruction, not state, and is left out of the comparison; `SetOrder`
compares positions as a map; `SetDevelop` compares keys after `normalize`
(today's `develop.rs` rule: floats to a fixed precision, absent = default);
`Batch` element-wise after sorting by target. A test reloads the catalog
between a stack edit and its undo and asserts no conflict is reported on an
untouched stack.

**Readers of `history.changes` and their replacement** (review): dropping
the column in v15 touches five readers.

| Reader | Today | After |
|---|---|---|
| `Catalog::rekey_grouping_keys` (lib.rs ~1195–1265, the #509 one-time pass behind meta `grouping_keys_history_rekeyed`) | rewrites `changes` for topic `stack/name` so old grouping keys match the new spelling | **the history half is deleted in the same change**: old rows are not migrated (JW), so there is nothing to re-key; the names-table half stays. The `grouping_keys_history_rekeyed` meta key and its test (`history.rs` ~638) go with it. |
| `mutations/history.rs::step` | six arms parse `changes` | the generic step reads `op`/`inverse` (§3.2) |
| `mcp.rs::list_history` (MCP `list_history`; the album skill uses it since #230 to see which photos have Develop edits) | reads `label`, `actor`, `topic`, `undone`, `created_at`; **not** `changes` | unchanged; `topic` is kept as the command id (`develop.set`), and the row gains `op` so a later skill can read which keys changed |
| history tests (`mutations/history.rs` tests, `crates/catalog/tests/*` that build `NewHistory`) | construct `changes` JSON per topic | construct `Op`s; the test names in §5 cover them |
| `Catalog::collection_adopt_files` (lib.rs, the move/adopt path; found by the builder in Phase A) | rewrites photo paths inside history rows with SQL `replace()` on `changes`, library scope and the `image:<path>` Develop scope | the same `replace()` on `op`, `inverse` and `prev`, matching the path as a **quoted JSON string** so `img_1.tif` never touches `img_1.tiff` |

Per-image Develop history is the same table with scope `image:<path>`; it
reads nothing the library scope does not.

### 3.2 History rows and the generic step

`history` gains two columns (`op`, `inverse`, both JSON) and keeps `topic`
for the label/filtering; `changes` is dropped (JW, 2026-09-05: nothing is
sacred before release, so no migration of existing rows — the table is
recreated at the schema bump, v15). `prev_msg` per target moves into a
`prev: Vec<(key, field, Option<msg_id>)>` column so the generic step can put
the previous message ids back without knowing the Op kind.

`history.rs::step` becomes one function:

1. Fetch the next entry (undo: newest applied; redo: oldest undone).
2. For every target in `inverse.targets()`: `last_change(key, field)` must
   equal the entry's `msg_id` (undo) or the stored `prev` (redo); a photo
   target must still exist. Else drop the entry → `Conflict`.
3. `let back = (if undo { inverse } else { forward }).apply(tx)?`; compare
   `back` with the Op it should have produced; mismatch → `Conflict`
   (transaction aborts).
4. Put message ids back as today (`set_last_change` / `clear_last_change`).
5. `history_set_state(id, !redo)`; return `Applied { label, facts }`.

~70 lines replacing ~185, with no per-kind arm. The six mutation files lose
their undo halves and keep only "parse the request, build the Op(s)".

### 3.3 `CommandSpec` and the registry (in `app/src-tauri/src/commands/`, new)

```rust
pub struct CommandSpec {
    /// Stable id, named by the rule in §3.3a ("photo.flag.set", "stack.cover.set").
    /// It is also the bus request topic: the old topic strings ("flag/set") are
    /// renamed everywhere in the same change (ui/*.js, tests, tools.json); no
    /// alias layer.
    pub id: &'static str,
    /// Human words: "Flag as pick".
    pub label: &'static str,
    /// Where a menu would put it; empty until a menu exists.
    pub menu: &'static [&'static str],
    /// Default keys, the same strings `KEYMAP` uses ("p", "x", "ctrl+z"); the UI
    /// seeds its KEYMAP from this list instead of its own table.
    pub keys: &'static [&'static str],
    /// JSON Schema for `params` — the same object `tools.json` carries today for
    /// the matching tool, so MCP can be generated from here.
    pub params: &'static str,
    /// Why it cannot run now, or Ok. Reads the catalog and the UI state the
    /// caller passed (screen, selection); never blocks.
    pub enabled: fn(&Ctx, &Value) -> Result<(), String>,
    /// Do it: produce Ops (recorded, undoable) and/or a reply value.
    pub run: fn(&Ctx, &Value) -> Result<Run, String>,
    /// Appears in `command_list` for agents.
    pub mcp: bool,
}

pub enum Run {
    /// Ops to apply as one transaction + one history entry (`None` label = Op's own),
    /// then `after`: file effects that run once the transaction has committed.
    Ops { ops: Vec<Op>, scope: String, label: Option<String>, after: Vec<Effect> },
    /// A query or an action outside the catalog (open a photo, scan): no history.
    Reply(Value),
}

/// A side effect outside the catalog, run after commit, never inside it.
/// Stored on the history row for the direction it belongs to, so undo and
/// redo can run theirs. Ops stay pure (§3.1); effects are the one named place
/// files are touched.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub enum Effect {
    /// Permanently delete a file Storylight created (an HDR merge output;
    /// hdr-merge-plan.md D1). Never a user's original: `path` must be a file
    /// the catalog records as `made_by: storylight`, checked at run time.
    DeleteOwnFile { path: String },
    /// Write a file from a stored recipe (redo of a merge re-runs it).
    RunRecipe { recipe: Value },
}

pub static COMMANDS: &[CommandSpec] = &[ /* one row per mutation today, plus history/undo, history/redo */ ];
```

#### 3.3a Naming rule (JW, 2026-09-05: "a 98% consistency rule for how commands are worded")

**`resource[.property].verb`**: noun first, **the verb is always present and
always from the list**, one lowercase word per segment, dotted, singular.
Properties are nouns, never verbs (`photo.flag.set`, not `photo.flag`). The
value goes in the parameters, never the name, and **`null` means "none"**:
clearing a flag is `photo.flag.set {flag: null}`, unpinning a cover is
`stack.cover.set {cover: null}`. One id per property, so undo is symmetric and
there is no `clear`/`unpin` twin to keep in step (JW, 2026-09-05).

| Today | Id | Params |
|---|---|---|
| `flag/set` | `photo.flag.set` | `{paths, flag: pick | reject | null}`; P/X/U bind to this with the three values |
| `stack/update` | `stack.set` | members, draft (the stack itself) |
| `stack/name` | `stack.name.set` | `{key, name | null}` |
| `stack/order` | `stack.order.set` | `{collection, positions}` |
| `stack/reset` | `stack.reset` | |
| `cover/set` | `stack.cover.set` | `{collection, cover | null}` |
| `develop/set` | `develop.set` | `{path, keys}` |
| `history/undo`, `history/redo` | `history.undo`, `history.redo`, `history.peek` | |

Why noun-first: an alphabetical list groups by resource, and `command_list`
reads as namespaces to an agent. Verb-first (our MCP `update_stack`,
`create_stack`) scatters them.

The verb list is fixed and grows only by editing it: **`set add remove open
close toggle select undo redo reset list get run search render cancel`**
(`search` and `render` added 2026-09-06 for the query tools, §3.4; `cancel`
added 2026-09-13 for `task.cancel`, JW item 157). No `rename`, `clear`,
`move`, `pin`: those are `.set` on a property. No two-word verbs
(`holdView` → `view.hold`), no camelCase, no plurals.

Enforced by a test: every `COMMANDS` id matches
`^[a-z]+(\.[a-z]+)*\.(set|add|remove|open|close|toggle|select|undo|redo|reset|list|get|run|search|render|cancel)$`;
exceptions live in one `NAMING_EXCEPTIONS` allowlist with a comment each,
capped at 2 entries (the 2%). None are expected today.

#### 3.3b Stress test: is the convention sturdy without being unwieldy? (JW, 2026-09-05)

The rule was tried against everything the app does today and the things
already on the todo list, and against four other conventions.

**Thirty commands under the rule.** Today's eight plus what the next months
need. Segments: 2 or 3 in every case; none needs 4.

| Command | Id | Note |
|---|---|---|
| flag pick/reject/clear | `photo.flag.set {flag}` | |
| rating | `photo.rating.set {rating}` | 0 = none |
| colour label | `photo.label.set {label}` | null = none |
| select photos | `photo.select {paths}` | a `Run::Reply` (UI state), not an Op |
| open in Develop | `photo.open {path}` | |
| remove from library (Recycle Bin) | `photo.remove {paths}` | |
| add photos to a stack / move between stacks | `stack.photo.add {stack, paths}` | the source stack loses them: one Op |
| take photos out of a stack | `stack.photo.remove {stack, paths}` | |
| new stack from photos | `stack.add {paths, name}` | |
| dissolve a stack | `stack.remove {stack}` | |
| merge two stacks | `stack.photo.add` with the other stack's members | no `merge` verb needed |
| split a stack | `stack.add` with the tail | no `split` verb needed |
| rename / unname | `stack.name.set {stack, name}` | |
| keep a draft | `stack.kept.set {stack, kept: true}` | |
| cover | `stack.cover.set {collection, cover}` | |
| stack order | `stack.order.set {collection, positions}` | |
| reset to drafts | `stack.reset {collection}` | |
| in-stack sort | `stack.sort.set {by: time | rating}` | view state, `Run::Reply` |
| stack view size | `view.stack.size.set {size: s | m | l}` | **the one 4-segment id**; or `stack.size.set` if `view` is dropped as a resource |
| full-height stack view | `view.stack.full.toggle` | 4 again; same choice |
| collection name | `collection.name.set` | |
| collection cover | `collection.cover.set` | (today `cover/set` is per collection: that is this row; `stack.cover.set` above is the stack's own) |
| group a collection (scan) | `collection.group.run {collection}` | `run` is the verb for jobs |
| sharpness / stats pass | `collection.analyze.run` | |
| HDR merge | `hdr.run {paths}` | the job; its outputs are Ops (`photo.add`) |
| develop a key | `develop.set {path, keys}` | |
| reset Develop | `develop.reset {path}` | |
| colour profile | `develop.profile.set {path, profile}` | |
| undo / redo / what's next | `history.undo`, `history.redo`, `history.get` | `peek` → `get` |
| import an event | `import.run {event, dest}` | not undoable (`Run::Reply`) |

Strain found and resolved:

- **`view.*`**: UI state that is not catalog data (stack size, sort, full
  height). They fit the rule but are not Ops; they are `Run::Reply` rows
  only if something other than the UI needs to invoke them. Decision: the UI
  keeps them local until an agent or a test asks; then they join as
  `view.<thing>.set`, and 4 segments is accepted for `view`.
- **Jobs** (scan, analyze, import, HDR): `run` covers them without inventing
  `scan`/`merge`/`import` verbs. The *results* of a job are Ops.
- **`merge`/`split`/`keep`/`dissolve`** all fall out as `add`/`remove`/`.set`
  on `stack` or `stack.photo`: no verb list growth.
- **Two "cover"s**: a stack's and a collection's. Noun-first keeps them apart
  (`stack.cover.set`, `collection.cover.set`); verb-first would need
  `set_stack_cover` / `set_collection_cover` and start the same scheme by
  accident.

**Alternatives, and why not:**

| Convention | Example | Fails on |
|---|---|---|
| verb-first snake (our MCP today) | `update_stack`, `set_flag` | `update` vs `set` vs `change` drift; scatters a resource's commands; the two covers |
| noun.verb, free verbs | `photo.flag`, `stack.rename` | "flag" is a noun here and a verb there; 98% needs a verb list anyway |
| noun[.property].verb, fixed verbs (**chosen**) | `photo.flag.set` | 4 segments for `view.*` (accepted) |
| REST-ish: resource id + method field | `{resource: "photo.flag", method: "set"}` | the same scheme with the verb in a second field; worse to read in a log line and in a keymap |
| LightCraft's | `library.holdView`, `stack.auto` | two-word camelCase verbs creep in (`holdView`, `autoSync`); no fixed verb list, so consistency is by taste |

What keeps it from being unwieldy: 13 verbs, `null` instead of `clear`
twins, `run` instead of a verb per job, properties instead of verbs for
anything that is a value. What keeps it sturdy: the regex test, the capped
exception list, and the rule that the value is a parameter.

Keys therefore bind to a `(command id, params)` pair, not a bare id; the
`KEYMAP` entry becomes `{ "p": ["photo.flag.set", {"flag": "pick"}] }`.

`commands::execute(ctx, id, params, actor, msg_id) -> Result<Value, String>`
is the one wrapper: look up → `enabled` → `run` → if `Ops`: one
`cat.transaction` that applies `Batch { ops }`, pushes the history row (forward,
inverse, prev ids, label, actor, scope), stamps `last_change` for every
target with `msg_id` → publish `facts()` → reply `{ changes, label, … }` as
today. A panic inside `run` is caught by the bus receiver already.

Registration: `mutations::init` becomes a loop over `COMMANDS` registering
`bus().receive(spec.id, …)` per row (one receiver per topic, as the bus
requires; the mailbox-per-topic ordering guarantee is unchanged). The
`history/undo` and `history/redo` rows run the generic step from §3.2 and
return `Run::Reply`.

`Ctx` is what every command may read: the catalog `Arc`, the current screen
(`mcp.rs` already keeps `ctx.screen`), and the selection *as the caller sent
it* in `params` (today the UI sends `paths`). No new shared mutable UI
state in Rust; that is a later decision (§7 Q3).

**How the HDR merge's undo fits** (review): `hdr.merge` returns
`Run::Ops { ops: [AddPhoto{…}, SetStacks{…}], after: [] }` with the DNG
already written by the merge task before the command commits (the file
exists first, the catalog row second, so a crash leaves a file and no row,
never the reverse). The history row stores, for the **undo** direction,
`[Effect::DeleteOwnFile { path }]` and for **redo** `[Effect::RunRecipe]`.
`history.undo` applies the inverse Ops in the transaction, commits, then runs
the undo effects; if a file effect fails the catalog is already consistent
(the row is gone) and the failure is reported, never silently ignored. D1's
"Are you sure? Can't be undone" confirm is the UI's: `history.peek` (a
`Run::Reply` command) returns the next entry's label and `destructive: true`
when its effects include a delete, the UI asks (unless the Settings toggle is
off), then sends `history.undo`. `AddPhoto`/`RemovePhoto` are the one new Op
kind this needs; they arrive with WP4, not here.

### 3.4 MCP from the registry

`mcp.rs::tools()` = the hand-written `tools.json` (the query and dev tools,
which are not commands) **plus one generated tool per `mcp: true` command**,
named from the id, noun-first, `.` → `_`: `photo_flag_set`, `stack_set`,
`stack_name_set`, `stack_order_set`, `stack_cover_set`, `stack_reset`,
`develop_set`, `history_undo`, `history_redo`; schema = the spec's,
description = the label. **The verb_noun mutation tools `update_frame`,
`create_stack`, `update_stack`, `delete_stack`, `undo`, `redo` are retired in
the same change** (JW, 2026-09-06: keeping them because "the docs cite them"
is "pretty weak grounds"; the naming rule is noun-first everywhere, as
#525's dev-tool rename just applied), and the skill docs and tests that
cite them are updated in that change. Two generic tools beside them:
`command_list` (every command: id, label, keys, schema, and `enabled` with
its reason for the selection passed in) and `command_run {id, params}`.
The `match name` in `mcp.rs` loses its mutation arms; generated tools and
`command_run` both go through `commands::execute`.

**The query tools are renamed to the same shape in the same change** (JW,
2026-09-06: "also change frames_list. Might as well be consistent. I'm open
to exceptions on a case by case basis but let's stick with the convention
unless it's messy"), matching #525's dev-tool names (`todo_list`,
`claim_add`): singular noun, verb last. They stay hand-written query tools,
not registry rows (nothing needs them there yet).

| Today | New |
|---|---|
| `list_frames` | `frame_list` |
| `list_collections` | `collection_list` |
| `list_catalog_sheets` | `sheet_list` |
| `list_capture_times` | `capture_time_list` |
| `list_history` | `history_list` |
| `get_sheet` | `sheet_get` |
| `get_crop` | `crop_get` |
| `get_frame_metrics` | `frame_metrics_get` |
| `get_frame_analysis` | `frame_analysis_get` |
| `current_screen_type` | `screen_get` |
| `search_by_tag` | `photo_search` |
| `rank_stack` | `stack_rank_get` |
| `render_frames` | `frame_render` |

`search` and `render` are verbs the §3.3a list lacked (you search photos,
you render frames); **they join the verb list** rather than being
exceptions, and will recur (`collection_search`). `rank` does not: a stack
*has* a rank, so it is a property and the tool reads it — `stack_rank_get`,
noun-property-verb like `stack.cover.set` (JW, 2026-09-06: "rank sounds like
a sub-resource"). The exception list stays empty.
The skill docs, `docs/building-mcp-tools.md`, the ui-smoke/MCP tests and
`mcp.rs`'s `match name` are updated together; no old name survives as an
alias.

A test pins that every spec's schema is valid JSON Schema, that no
`tools.json` entry names a retired verb_noun mutation tool, that every
generated tool name is its command's id with `.` → `_`, and that every
`Bus.request("…")` topic the UI sends is a registry id (replacing
ui-smoke's "every request topic has a receiver" check with "… is a
command").

### 3.5 Keyboard

`library.js` keeps a compiled-in `KEYMAP` default table (as today) so keys
work from the first frame; at startup it calls the Tauri command
`command_list` once and, **when the reply arrives**, overlays the registry's
defaults and labels and re-applies the user's overrides (catalog meta, as
now). If the call fails or is slow the compiled-in table stays in force and
the failure is logged — the keyboard never waits on it (review). A test
asserts the compiled-in defaults equal the registry's (so the two cannot
drift; the UI copy is a cache, not a second source). `KEYMAP_LABELS` goes
away (labels come from the registry, with the compiled-in copy as the
fallback).

### 3.5a Messages carry commands; Ops never travel (JW asked, 2026-09-05)

The messaging model (docs/design/messaging.md) is unchanged in shape; only
what the request names changes.

| Message | Carries | Example |
|---|---|---|
| **Request** (one receiver, never dropped) | **the command id and its params** — the topic *is* the id | `photo.flag.set {paths, flag: "pick", actor}` |
| **Reply** `<id>/done` / `<id>/failed` | what the command returned: the changes, the label, the history id | `photo.flag.set/done {changes: [...], label: "Pick 3 frames"}` |
| **Fact** (broadcast, best effort) | what changed, for screens to repaint from | `photo.flag.changed {changes, by}` |
| **History row** (catalog, persisted) | the Ops: forward, inverse, prev message ids, effects | never on the bus |

Why commands on the wire and not Ops: a sender (the UI, an MCP tool, a test)
expresses *intent* at the user's level — "flag these", "rename this" — and
the receiver decides what that means in catalog terms. That is where the
label is made, the journal is written and the Ops are produced, all in one
place.

`enabled` is checked **twice, from the one definition** (JW, 2026-09-05):
the sender asks it first (through `command_list`, to show or grey out the
option, or to tell an agent "not now" without a round trip), and the
receiver runs it again on receipt, because the world can change between the
question and the request and a sender can be wrong. The registry row is the
single definition, so the two checks cannot disagree. If Ops travelled, a sender could bypass
every one of those by sending a raw `SetFlag`; and the catalog's write
vocabulary would become a public contract the UI has to track. Ops stay a
Rust type inside the catalog crate.

Undo is itself a command (`history.undo`): the request carries no Ops; the
receiver reads the stored inverse from the history row and applies it.

**Fact topics follow the same rule** so a log reads as one language:
`resource[.property].<past verb>`, with **three fact verbs mirroring the
three write verbs** — `added` / `changed` / `removed` for `add` / `set` /
`remove` (JW, 2026-09-05: one `changed` would hide "it is gone" from a
listener; a screen showing a stack must tell a rename from a dissolve without
reading a `cause` field). `reset` announces as `changed`. A batch is one
fact carrying a list, as today. Queries (`get`, `list`) announce nothing;
they reply.

`flag/changed` → `photo.flag.changed`; `stack/changed` with `cause` →
`stack.added` / `stack.changed` / `stack.removed` as the case is;
`develop/changed` → `develop.changed`; `collection/cover` →
`collection.cover.changed`. Jobs (`run`) keep their lifecycle family, which
already exists for scans: `started` / `progressed` / `done` / `failed`
(`collection.group.started`…). Noted, not solved here: `done` is also the
reply suffix; they travel on different channels (a reply carries
`reply_to`), which is part of the reply discussion JW deferred. Renamed in
the same change as the request topics (one grep, the same files).
`Op::facts()` produces them.

### 3.5b Send-and-forget is the default; only MCP and tests wait (JW, 2026-09-05)

JW's question was not "should replies be reliable" but "do we *need*
send-and-wait at all". Answer: not inside the app.

- **The UI never awaits a request.** It sends, paints optimistically, and
  repaints from the fact (`photo.flag.changed`, `stack.changed`…) like every
  other screen. Ordering needs no wait: a topic's receiver serves its inbox
  FIFO, so P then X on one photo lands in that order.
- **State that a reply used to carry comes from the fact.** `stack.set`
  today returns the new stacks to its caller; after this, `stack.changed`
  carries them and the caller reads them from the fact. **Deferred (JW,
  item 94, 2026-09-12: "ok with your recommendation: keeping stack edits
  waiting for now, and doing #45 first"):** `stack.set` and `stack.reset`
  stay commands that return the new groupings to their sender and the UI
  keeps awaiting them; they convert to send-and-forget later, once the
  facts carry the groupings and #45 (batched background catalog writes) has
  made the wait short. #554 measures that wait first.
- **Failure must still reach the sender**, or an optimistic paint lies
  forever. The sender subscribes to the outcome for *its own message id*
  before sending (`Bus.onOutcome(id, cb)` in JS: fires once on the
  `<id>/done` or `<id>/failed` addressed to it, never dropped). That is the
  only "waiting" there is: a subscription, not a blocked caller. On
  `failed` the UI reverts its optimistic paint and shows the reason.
- **MCP tools wait** (`bus().call`, off the UI thread) because MCP is
  request/response by protocol; returning "accepted" and making agents poll
  `list_history` would be worse for them. **Tests wait** because they must
  know when to assert. Those two are the whole list.

**Idempotency** (JW asked, 2026-09-05): three identical
`photo.flag.set {123, pick}` requests carry three message ids. The first
applies, records one history row, publishes one `photo.flag.changed` and
answers its sender `done {changes: [123]}`. The second and third find the
flag already set: the Op returns the empty `Batch`, so **no history row, no
fact, no `last_change` stamp** (the undo chain is untouched), but each
sender still gets its own outcome `done {changes: []}` — the outcome is per
request, the fact is per actual change. Test 10 covers it. The same message
id delivered twice cannot happen on this bus (requests are never dropped,
so nothing retries); if a retry path is ever added, the receiver dedupes by
id (CONTRIBUTING §6b: the receiver owns dedupe).

Today's UI has 15 `Bus.request` sites, 11 of them `await`ed
(`library.js` 121, 603, 749, 1564, 2569, 2677, 3286, 3298, 3353, 3361;
`develop.js` 1908). Phase B converts them: send, paint, repaint on the fact;
the `history.undo` sites show the conflict/nothing outcome from the outcome
subscription instead of the awaited value. `docs/design/messaging.md`
gets this as its rule ("the UI never awaits; MCP and tests do").

### 3.6 Interaction bracket (for Develop drags and, later, HDR region edits)

Today Develop sends `develop/set {before, after}` per gesture from the UI's
`commitUndoSnapshot`. Keep that: the UI is the one that knows a gesture's
extent. Record it in the registry as the rule: a command's `run` may be
called once per gesture; previews during a drag never go through
`execute`. (LightCraft's begin/end interaction is the same rule enforced in
Rust; ours is enforced by the UI, which is fine for now.)

### 3.7 Explicitly not undoable

Keep today's list and make it visible: `stack/reset`'s re-cluster output is
not an Op (the scan writes draft stacks outside the history; the *kept* stacks
it removed are, so one undo brings them back — unchanged). Scans, EXIF/stats
passes, sidecar seeding, imports: `Run::Reply`, never history. A test idiom
for builders: `assert_eq!(history_len_after, before, "not an undo step")`.

## 4. Files

| File | Change |
|---|---|
| `crates/catalog/src/ops.rs` (new) | `Op`, `apply`, `targets`, `facts`, `label`; `normalize` moved here from `mutations/develop.rs` |
| `crates/catalog/src/schema.rs`, `lib.rs` | v15: `history` gets `op`, `inverse`, `prev`, `effects_undo`, `effects_redo` (JSON), drops `changes`; `NewHistory` updated; `HistoryEntry` carries the parsed Ops; the history half of `rekey_grouping_keys` and the `grouping_keys_history_rekeyed` meta key are deleted |
| `app/src-tauri/src/commands/mod.rs` (new) | `CommandSpec`, `Run`, `Ctx`, `COMMANDS`, `execute`, `list` |
| `app/src-tauri/src/mutations/{flag,stack,order,name,cover,develop}.rs` | keep request parsing and `publish_changed`; delete the catalog writes and the undo halves; each exports its `CommandSpec` row |
| `app/src-tauri/src/mutations/history.rs` | the generic `step`; `handle` unchanged in shape |
| `app/src-tauri/src/mutations/mod.rs` | `init` registers one receiver per `COMMANDS` row |
| `app/src-tauri/src/mcp.rs` | tools = `tools.json` + generated; mutation arms → `commands::execute`; `command_list`, `command_run` |
| `crates/mcp-proxy/tools.json` | the verb_noun mutation tools are removed; the query/dev tools stay; generated command tools are appended at runtime from the specs |
| `docs/` skill and MCP docs citing `update_frame`, `create_stack`, `update_stack`, `delete_stack`, `undo`, `redo` | updated to the generated names in the same change |
| `ui/library.js` | `KEYMAP` seeded from `command_list`; `KEYMAP_LABELS` removed |
| `docs/design/messaging.md` | §"A mutation, end to end" rewritten around `execute`; §Undo gains "apply returns the inverse; state check by re-deriving"; new rule: the UI never awaits a request, MCP and tests do (§3.5b) |
| `CONTRIBUTING.md` | §6b item 2/3 corrected, new §6c Commands and Ops (§7 of this plan; goes to the Code Reviewer as a diff with Phase B) |
| `docs/app.md`, `docs/async.md` | one paragraph each |

## 5. Tests (fail first)

`crates/catalog/src/ops.rs`:
1. `every_op_kind_round_trips`: for each kind, `inv = op.apply()`; `back = inv.apply()`; `back == op` (normalised). Property-test the flag and develop kinds over random values (proptest is already a dependency somewhere? if not, a loop over a small grid).
2. `a_no_op_returns_an_empty_batch` (flag already set).
3. `batch_inverse_is_reversed_order`.
4. `targets_cover_every_key_the_old_arms_checked` — pins the key strings `stack::key`, `name::key`, `order::key`, `cover::key` so the conflict rule's keys do not drift.

`mutations/history.rs` (rewrite the existing tests against the generic step; keep their names where the behaviour is the same):
5. undo/redo round-trips for each kind (today's tests, now one parametrised loop).
6. `a_state_change_outside_the_history_is_a_conflict` — rename a stack directly, undo → Conflict, entry dropped (today's per-arm checks, now generic).
7. `undo_after_the_photo_moved_is_a_conflict` and `undoing_a_dissolve_after_a_member_moved_is_a_conflict_not_a_ghost` (existing).
8. `five_changes_to_one_photo_unwind_one_at_a_time` (prev ids).

`commands/`:
9. `ids_follow_the_naming_rule_are_unique_and_every_ui_request_topic_is_a_command` (reads `ui/*.js` for `Bus.request("…")` like ui-smoke's receiver check does).
10. `execute_records_one_history_entry_per_call_and_none_for_a_no_op`.
11. `enabled_reason_is_returned_without_running` (a disabled command returns the reason and no Ops).
12. `spec_schemas_are_valid_generated_tool_names_follow_the_ids_and_no_retired_tool_name_remains`.
13. `an_untouched_stack_undo_round_trips_after_a_reload_with_no_false_conflict` (same_effect, §3.1).
14. `undo_effects_run_after_commit_and_a_failed_effect_is_reported` (a fake `DeleteOwnFile` on a missing path: the row is gone, the reply carries the error).
15. `compiled_in_keymap_defaults_equal_the_registry`.

ui-smoke: `KEYMAP defaults come from command_list and the editor still rebinds` (adapt the existing keymap checks).

## 6. Order of work

**A. Ops + generic history (2 days).** `ops.rs`, schema v15, rewrite
`history::step`, slim the six mutation files to parse → Op. Behaviour
identical from the outside (same topics, same replies, same facts). Tests
1–8. Run the app: P/X/U, rename, pin cover, reorder, Develop drag, undo/redo
of each, MCP `undo`.

**B. Registry (1–2 days).** `commands/`, `execute`, `init` from `COMMANDS`,
MCP generation + `command_list`/`command_run`, `KEYMAP` seeded from the
registry; the UI's `await Bus.request` sites become send + repaint-on-fact
with an outcome subscription for failures (§3.5b). Tests 9–12 + ui-smoke
(add: `a failed request reverts the optimistic paint and shows the reason`;
`a stack edit repaints from stack.changed without awaiting the reply`).

As built (the builder's split, in todo #526): **B1** (landed ec4b41e) is
the registry with one row per request wrapping today's handlers, and the
topic rename: request topics are the command ids (`flag/set` →
`photo.flag.set`, `stack/update` → `stack.set`, `stack/name` →
`stack.name.set`, `stack/order` → `stack.order.set`, `stack/reset` →
`stack.reset`, `cover/set` → `stack.cover.set`, `develop/set` →
`develop.set`, `history/undo|redo` → `history.undo|redo`); facts renamed
(`flag/changed` → `photo.flag.changed`, `stack/changed` → `stack.changed`,
`develop/changed` → `develop.changed`, `develop/saved` → `develop.saved`,
`collection/cover` → `collection.cover.changed`). B1 keeps
`photo.flag.set` on 1/−1/0 and `stack.changed` with `cause`. **B4** does the
`pick`/`reject`/null flag values and the `added`/`changed`/`removed` split
of §3.5a. **B6**, a new last step after B5, routes `Run::Ops` through
`execute`. The other plan docs were renamed to the new topics with B1.

**C.** Non-mutating actions (open photo, navigate, scan) join the registry
as `Run::Reply` rows as they are touched, not ahead of need.

Builder notes: schema and the history table are "larger change" per
CONTRIBUTING (schema claim via `schema_claim_add`); no migration of
old history rows (JW); the bus's one-receiver-per-topic rule is kept, so
registration order does not matter.

## 7. The rules this adds to CONTRIBUTING (lands with Phase B)

JW (2026-09-05): the standard practices must list messaging and
send-and-forget accurately, and gain commands and Ops. The practices live in
CONTRIBUTING §6b ("Never do synchronous work on the window's thread"). It is
accurate about the bus (one receiver per topic, requests never dropped and
served FIFO, the (a)/(b)/(c) order) with one gap: it files `Bus.request` under
(b) "direct message and forget", but today's UI *awaits* its promise at 11
sites, which is (c) in practice. Rule docs go to the Code Reviewer as a diff
and must describe code that exists, so these land **in the same change as
Phase B**, not before. Exact text:

**§6b, item 2, replace the `Bus.request` sentence with:**

> `Bus.request` in ui/bus.js is (b) only when its promise is *not awaited*:
> the UI sends, paints optimistically, and repaints from the fact
> (`photo.flag.changed`…). A sender that must learn the outcome (a failure
> to revert, an undo's conflict) subscribes for its own message id with
> `Bus.onOutcome(id, cb)` before sending; nothing waits. An `await
> Bus.request(…)` is (c) and needs the same justification as `Bus::call`.
> Replies are never dropped by the bus; a reply missing for 10 s is logged;
> for 60 s the request fails and is logged as an error.

**§6b, item 3, add to the allowed list:** "a test that must know when to
assert".

**New §6c. Commands and Ops** (after §6b):

> Every change a person or agent can ask for is a **command**: one row in
> `app/src-tauri/src/commands/COMMANDS` (id, label, keys, JSON-Schema params,
> `enabled`, `run`). Every change the catalog can make is an **Op**
> (`crates/catalog/src/ops.rs`): plain data whose `apply` returns the inverse
> Op. Design: @docs/design/commands-and-ops.md.
>
> - **A new change to the catalog (anything recorded for undo) is a command
>   row, never a new Tauri command, bus topic or MCP tool on its own.** The
>   row is the bus receiver, the MCP entry (`command_list`/`command_run`) and
>   the keymap default. Tests fail on a `Bus.request` topic or a `tools.json`
>   command that is not a row. Read-only queries and actions outside the
>   catalog (open a photo, a scan, `list_frames`) may stay Tauri commands or
>   query tools until the registry needs them.
> - **Ids are `resource[.property].verb`**, the verb always present and from
>   the fixed list in `commands/mod.rs` (`set add remove open close toggle
>   select undo redo reset list get run`); the value is a parameter and
>   `null` means none (`photo.flag.set {flag: null}`). Facts are
>   `resource[.property].added|changed|removed`; jobs announce
>   `started|progressed|done|failed`. A test enforces the regex; the
>   exception list is capped at two.
> - **A command's catalog changes are Ops, applied in one transaction by
>   `commands::execute`**, which records the history row (forward, inverse,
>   previous message ids, effects) and publishes the facts. A command never
>   writes the catalog directly, and an Op never reads the bus, the UI or a
>   file. File side effects are `Effect`s run after commit.
> - **A new kind of change is a new Op variant with its inverse**, in one
>   place, with a round-trip test (`apply` then `apply` the inverse equals the
>   original) and a `same_effect` that ignores incidental fields. Undo is not
>   written per feature.
> - **`enabled` is checked twice from one definition**: by the sender, to show
>   or grey out the option or tell an agent "not now", and by the receiver on
>   receipt. Neither alone is enough.
> - **Messages carry the command id and params; Ops never travel.** The
>   request topic is the id. The UI sends and does not await (§6b).
> - **Not undoable, by name:** scans, analysis passes, sidecar seeding,
>   imports, and `stack.reset`'s re-clustered drafts. Such a command returns
>   `Run::Reply`; its test asserts the history length is unchanged ("not an
>   undo step").

Also one line in §6 "Say exactly what is true": a command's label is what
the history and the log show, so it says what changed ("Pick 3 frames"),
not what was asked.

## 8. For JW (recommendations in brackets)

- **Q1.** Decided by the naming rule (§3.3a): ids are renamed now
  (`photo.flag.set`) and every sender (ui/*.js, tests, tools.json) is renamed
  in the same change; no alias layer.
- **Q2.** `stack/reset` stays undoable as today (kept stacks come back; the
  re-clustered drafts do not)? [yes, unchanged]
- **Q3.** Decided (JW, 2026-09-06: "the first"): for `enabled`, the caller
  sends the selection with each query; Rust keeps no mirror of the UI's
  selection. Revisit only if a native menu bar needs to grey items out on
  its own.
- **Q4.** Decided (JW, 2026-09-06): MCP mutation tools are generated from
  the command ids, noun-first (`photo_flag_set`); the verb_noun names
  (`update_frame`, `create_stack`, `update_stack`, `delete_stack`, `undo`,
  `redo`) are retired in the same change and the skill docs updated. No
  doubling, since the old names go rather than coexist.
