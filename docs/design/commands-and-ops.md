# Commands and Ops: one list of actions, one vocabulary of changes, undo by inverse

**Status:** v1.1 (2026-09-05; v1 plus the naming rule), planner, for the Code Reviewer and then a
builder. JW decided to do this on 2026-09-05 ("love it. Let's do it") after
the LightCraft comparison (@docs/design/lightcraft-comparison.md §12). The
command palette (`/fl…` autocomplete) is the first consumer and gets its own
plan after this lands; this document only makes sure the palette has
something to search.

## 1. In plain English

Two ideas, two names.

**An Op is a change record.** "Set the flag on photo 42 to Pick." Plain data,
no code. The catalog has a short, fixed list of Op kinds (set flag, rename,
set cover, replace these piles, set the order, set these develop keys). The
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
keyboard, the palette, MCP tools, a future menu bar, the tests — reads that
one array. One wrapper around every command does the things no caller may
forget: apply the Ops in one transaction, record the undo entry, publish the
facts the screens repaint from, reply.

Many commands produce few Op kinds. Undo lives entirely on the Op side;
menus, shortcuts, MCP and the palette live entirely on the command side.

## 2. What we have today (and why it is close)

| Piece | Where | State |
|---|---|---|
| Change requests | `app/src-tauri/src/mutations/{flag,pile,order,name,cover,develop}.rs`, one bus request topic each (`flag/set`, `pile/update`, `pile/name`, `pile/order`, `pile/reset`, `cover/set`, `develop/set`), registered in `mutations/mod.rs::init` | each receiver reads old state, writes new, stamps `last_change`, pushes a `NewHistory { topic, changes: <JSON shaped per topic> }` row, publishes its fact |
| Undo/redo | `mutations/history.rs::step` | **one `match` on the topic with six arms** (lines 103–285), each re-implementing the same four steps: check every target's `last_change` message id (JW's rule), check the stored state still matches, write the other side, put the previous message id back, mark the row. ~30 lines per arm, copy-pasted with variations; a new change kind means a seventh arm |
| History rows | `crates/catalog` `history` table: `scope, msg_id, topic, actor, label, changes, undone` | `changes` is opaque JSON only the matching arm can read |
| Conflict rule | `last_change(path, field)` per photo/pile/collection | JW's design, kept as is |
| MCP tools | `crates/mcp-proxy/tools.json` (33 hand-written tools) + a `match name` in `mcp.rs` (~1,000 lines) | `update_frame` → `flag/set`, `update_pile` → `pile/update` by hand; the query tools (`list_frames`, `get_sheet`…) are not mutations and stay |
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
    SetName   { scope: String, key: String, name: Option<String>, pile: Option<String> /* uuid whose own name follows */ },
    SetCover  { collection: String, cover: Option<String> },
    SetPiles  { collection: String, piles: Vec<PileSnap>, remove: Vec<String> /* uuids */, ungroup: Vec<String> /* files back to no entry */ },
    SetOrder  { collection: String, positions: Vec<Position> },
    SetDevelop{ path: String, keys: Map<String, Value> /* only the keys this op sets */ },
    Batch     (Vec<Op>),
}
```

These are today's six `changes` shapes with `before`/`after` split into two
Ops. `PileSnap` and `Position` already exist. Rules:

- `Op::apply(&self, tx: &CatalogTx) -> Result<Op>`: performs the change and
  returns the inverse, built from what it read before writing. `SetFlag`
  reads `flag_of`, writes, returns `SetFlag { path, flag: old }`. `SetPiles`
  snapshots the touched piles (`pile::snaps`) and returns `SetPiles` with
  those snaps and the uuids it created in `remove`. `Batch` applies in order
  and returns the inverses **in reverse order**. An Op that changes nothing
  (flag already Pick) returns `Batch(vec![])`, the no-op, and the command
  layer records nothing (today's "pressing P on a pick records nothing").
- `Op::targets(&self) -> Vec<(String, &'static str)>`: the `(key, field)`
  pairs JW's `last_change` check runs on. Today's keys stay: the photo path
  for flags and develop, `pile::key(uuid)`, `name::key`, `order::key`,
  `cover::key`. `Batch` is the union.
- `Op::facts(&self) -> Vec<Fact>`: what to publish after it applied
  (`flag/changed {changes}`, `pile/changed {collection, cause}`,
  `develop/changed {path, edit}`, `collection/cover`). `Batch` merges by
  collection so one re-cluster publishes one `pile/changed`.
- `Op::label(&self, actor) -> String`: "Pick 3 frames", "Claude: Rename
  stack". A command may override it.
- No Op reads the bus, the UI, or files. Pure catalog.

The **state check** today's arms do by hand (piles/order/name/cover must
still look as the step left them) becomes generic and free: to undo, apply
the stored inverse inside the transaction and compare *the inverse it
returns* with the stored forward Op (after `normalize`, which today's
`develop.rs` already has). If they differ, something changed the state
outside the history: return `Err(Conflict)` so the transaction rolls back,
drop the entry, report — exactly today's behaviour, from one piece of code.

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
    /// Stable id, named by the rule in §3.3a ("photo.flag", "pile.cover.set").
    pub id: &'static str,
    /// Old request topics this command also answers to ("flag/set"), so the UI
    /// and MCP keep working while they migrate; retired when the palette lands.
    pub aliases: &'static [&'static str],
    /// What the palette and a menu show: "Flag as pick".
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
    /// Ops to apply as one transaction + one history entry (`None` label = Op's own).
    Ops { ops: Vec<Op>, scope: String, label: Option<String> },
    /// A query or an action outside the catalog (open a photo, scan): no history.
    Reply(Value),
}

pub static COMMANDS: &[CommandSpec] = &[ /* one row per mutation today, plus history/undo, history/redo */ ];
```

#### 3.3a Naming rule (JW, 2026-09-05: "a 98% consistency rule for how commands are worded")

**`resource[.child].verb`**: noun first, verb last, one lowercase word per
segment, dotted, singular. The value goes in the parameters, never the name.

| Today | Id | Note |
|---|---|---|
| `flag/set` | `photo.flag` | P/X/U bind to `(photo.flag, {flag: pick|reject|clear})` |
| `pile/update` | `pile.set` | members/name/draft as today |
| `pile/name` | `pile.rename` | |
| `pile/order` | `pile.order.set` | the order is a child of the pile set |
| `pile/reset` | `pile.reset` | |
| `cover/set` | `pile.cover.set` | the cover is a child of the pile |
| `develop/set` | `develop.set` | |
| `history/undo`, `history/redo` | `history.undo`, `history.redo` | |

Why noun-first: the palette's `/pi` shows every pile command together, an
alphabetical list groups by resource, and `command_list` reads as
namespaces to an agent. Verb-first (our MCP `update_pile`, `create_pile`)
scatters them.

The verb list is fixed and grows only by editing it: `set clear add remove
rename move open close toggle select undo redo reset list get run`. No
two-word verbs (`holdView` → `view.hold`), no camelCase, no plurals.

Enforced by a test: every `COMMANDS` id matches
`^[a-z]+(\.[a-z]+)*\.(set|clear|add|remove|rename|move|open|close|toggle|select|undo|redo|reset|list|get|run)$`;
exceptions live in one `NAMING_EXCEPTIONS` allowlist with a comment each,
capped at 2 entries (the 2%). None are expected today.

Keys therefore bind to a `(command id, params)` pair, not a bare id; the
`KEYMAP` entry becomes `{ "p": ["photo.flag", {"flag": "pick"}] }`.

`commands::execute(ctx, id, params, actor, msg_id) -> Result<Value, String>`
is the one wrapper: look up → `enabled` → `run` → if `Ops`: one
`cat.transaction` that applies `Batch(ops)`, pushes the history row (forward,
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
it* in `params` (today the UI sends `paths`; the palette will send
`{selection: [...]}` with every query). No new shared mutable UI state in
Rust; that is a later decision (§7 Q3).

### 3.4 MCP from the registry

`mcp.rs::tools()` = the hand-written `tools.json` (queries, dev tools, kept)
**plus** one generated tool per `CommandSpec` with `mcp: true`, named by the
id with `/` → `_` (`flag_set`), schema = `spec.params`, description =
`label`. The existing names `update_frame`, `create_pile`, `update_pile`,
`delete_pile`, `undo`, `redo` stay as thin aliases (the skill docs cite
them). Two generic tools: `command_list` (id, label, keys, enabled-now with
the reason, schema) and `command_run {id, params}`. The `match name` in
`mcp.rs` loses its mutation arms; they go through `commands::execute`.

A test pins that every generated tool's schema is valid JSON Schema and that
every `Bus.request("…")` topic the UI sends is a registry id (replacing
ui-smoke's "every request topic has a receiver" check with "… is a command").

### 3.5 Keyboard and the palette's needs

`library.js` `KEYMAP` defaults come from a new Tauri command `command_list`
at startup (one call, cached), keyed by command id; the user's overrides
stay in the catalog meta as now. `KEYMAP_LABELS` goes away (labels come from
the registry). The palette (next plan) needs only: `command_list` with
`enabled` reasons for the current selection, and `command_run`. Both exist
after this work.

### 3.6 Interaction bracket (for Develop drags and, later, HDR region edits)

Today Develop sends `develop/set {before, after}` per gesture from the UI's
`commitUndoSnapshot`. Keep that: the UI is the one that knows a gesture's
extent. Record it in the registry as the rule: a command's `run` may be
called once per gesture; previews during a drag never go through
`execute`. (LightCraft's begin/end interaction is the same rule enforced in
Rust; ours is enforced by the UI, which is fine for now.)

### 3.7 Explicitly not undoable

Keep today's list and make it visible: `pile/reset`'s re-cluster output is
not an Op (the scan writes draft piles outside the history; the *kept* piles
it removed are, so one undo brings them back — unchanged). Scans, EXIF/stats
passes, sidecar seeding, imports: `Run::Reply`, never history. A test idiom
for builders: `assert_eq!(history_len_after, before, "not an undo step")`.

## 4. Files

| File | Change |
|---|---|
| `crates/catalog/src/ops.rs` (new) | `Op`, `apply`, `targets`, `facts`, `label`; `normalize` moved here from `mutations/develop.rs` |
| `crates/catalog/src/schema.rs`, `lib.rs` | v15: `history` gets `op`, `inverse`, `prev` (JSON), drops `changes`; `NewHistory` updated; `HistoryEntry` carries the parsed Ops |
| `app/src-tauri/src/commands/mod.rs` (new) | `CommandSpec`, `Run`, `Ctx`, `COMMANDS`, `execute`, `list` |
| `app/src-tauri/src/mutations/{flag,pile,order,name,cover,develop}.rs` | keep request parsing and `publish_changed`; delete the catalog writes and the undo halves; each exports its `CommandSpec` row |
| `app/src-tauri/src/mutations/history.rs` | the generic `step`; `handle` unchanged in shape |
| `app/src-tauri/src/mutations/mod.rs` | `init` registers one receiver per `COMMANDS` row |
| `app/src-tauri/src/mcp.rs` | tools = `tools.json` + generated; mutation arms → `commands::execute`; `command_list`, `command_run` |
| `crates/mcp-proxy/tools.json` | mutation tools stay as aliases (name, description) with `"command": "flag/set"` pointing at the registry; schemas move to the specs |
| `ui/library.js` | `KEYMAP` seeded from `command_list`; `KEYMAP_LABELS` removed |
| `docs/design/messaging.md` | §"A mutation, end to end" rewritten around `execute`; §Undo gains "apply returns the inverse; state check by re-deriving" |
| `docs/app.md`, `docs/async.md` | one paragraph each |

## 5. Tests (fail first)

`crates/catalog/src/ops.rs`:
1. `every_op_kind_round_trips`: for each kind, `inv = op.apply()`; `back = inv.apply()`; `back == op` (normalised). Property-test the flag and develop kinds over random values (proptest is already a dependency somewhere? if not, a loop over a small grid).
2. `a_no_op_returns_an_empty_batch` (flag already set).
3. `batch_inverse_is_reversed_order`.
4. `targets_cover_every_key_the_old_arms_checked` — pins the key strings `pile::key`, `name::key`, `order::key`, `cover::key` so the conflict rule's keys do not drift.

`mutations/history.rs` (rewrite the existing tests against the generic step; keep their names where the behaviour is the same):
5. undo/redo round-trips for each kind (today's tests, now one parametrised loop).
6. `a_state_change_outside_the_history_is_a_conflict` — rename a pile directly, undo → Conflict, entry dropped (today's per-arm checks, now generic).
7. `undo_after_the_photo_moved_is_a_conflict` and `undoing_a_dissolve_after_a_member_moved_is_a_conflict_not_a_ghost` (existing).
8. `five_changes_to_one_photo_unwind_one_at_a_time` (prev ids).

`commands/`:
9. `ids_follow_the_naming_rule_are_unique_and_every_ui_request_topic_is_a_command_or_alias` (reads `ui/*.js` for `Bus.request("…")` like ui-smoke's receiver check does).
10. `execute_records_one_history_entry_per_call_and_none_for_a_no_op`.
11. `enabled_reason_is_returned_without_running` (a disabled command returns the reason and no Ops).
12. `generated_mcp_tools_have_valid_schemas_and_aliases_resolve`.

ui-smoke: `KEYMAP defaults come from command_list and the editor still rebinds` (adapt the existing keymap checks).

## 6. Order of work

**A. Ops + generic history (2 days).** `ops.rs`, schema v15, rewrite
`history::step`, slim the six mutation files to parse → Op. Behaviour
identical from the outside (same topics, same replies, same facts). Tests
1–8. Run the app: P/X/U, rename, pin cover, reorder, Develop drag, undo/redo
of each, MCP `undo`.

**B. Registry (1–2 days).** `commands/`, `execute`, `init` from `COMMANDS`,
MCP generation + `command_list`/`command_run`, `KEYMAP` seeded from the
registry. Tests 9–12 + ui-smoke.

**C. Palette** — separate plan, after JW's conversation about it. **D.**
Non-mutating actions (open photo, navigate, scan) join the registry as
`Run::Reply` rows only as the palette needs them.

Builder notes: schema and the history table are "larger change" per
CONTRIBUTING (schema claim via `dev_create_schema_claim`); no migration of
old history rows (JW); the bus's one-receiver-per-topic rule is kept, so
registration order does not matter.

## 7. For JW (recommendations in brackets)

- **Q1.** Decided by the naming rule (§3.3a): ids are renamed now
  (`photo.flag`); today's topic strings are `aliases` so the UI, MCP skill docs
  and tests keep working, and the aliases are retired with the palette.
- **Q2.** `pile/reset` stays undoable as today (kept piles come back; the
  re-clustered drafts do not)? [yes, unchanged]
- **Q3.** For `enabled` ("why is this greyed out"), the caller sends the
  selection with each query, or Rust keeps a mirror of the UI's selection?
  [caller sends it; no shared mutable UI state in Rust until a menu bar
  needs it]
- **Q4.** MCP tool names: keep `update_frame` & co. as aliases, add
  `command_list`/`command_run`, generated `flag_set`-style names too? [keep
  aliases + generic two; skip the generated per-command names until the
  aliases are retired, so the tool list doesn't double]
