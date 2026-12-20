# Messaging for changes, and undo

Status (2026-10-18): **flags, stack edits, stack/single names, collection cover,
Reset to drafts and Develop edits are requests and undoable** (Develop with one
history per photo); the HDR merge and tag edits record history too (the `commands/` files that call
`history::record`), each change stored as an op and its inverse (schema v15 and later). Colour labels now have a UI setter (#111).
The in-app check of the undo flows is on JW's first-run list, not yet done. Code: `crates/bus` (Requests),
`app/src-tauri/src/commands/`, the schema version is `CURRENT_VERSION` in `crates/catalog/src/schema.rs`.

**Develop has two writers of the edit row.** During a drag the UI saves live: the
`develop.set` (`step: false`) request on the `ui_writes` lane (debounced, off the window thread;
the old `develop_save` command is gone, #166(d)). At the end of each gesture the UI
sends `develop.set` with the state before and after, which the `commands/develop.rs`
receiver writes and records in that photo's own history (only the settings that
gesture changed). The live save is not a history step; the gesture's request is.

## Why this exists

JW asked for messaging "so we could have async": work *happens* by messages —
a sender posts a request and carries on, a receiver does the work, the result
comes back as a message. What the 2026-08-16 work built was a broadcast
**notification** bus (`crates/bus`), and "converting actions to messaging"
only added announcements after still-direct calls. Only `control/pause` was
genuinely message-driven. That gap was found on 2026-08-23, and this is the fix
(JW chose option 2 of four: *messaging for changes, the bus stays for notices*).

## Two kinds of message

| | Broadcast (facts) | Request (work) |
|---|---|---|
| Example | `photo.flag.changed`, `scan/done`, `photo.added` | `photo.flag.set`, `history.undo` |
| Who handles it | every subscriber | exactly **one** receiver |
| Delivery | best-effort; drops when flooded | **never dropped** (unbounded inbox) |
| Order | publish order | FIFO per receiver, own thread; the commands share one lane (below) |
| Answer | none | reply `<topic>/done` or `/failed`, `reply_to` = request id |

Every request also carries `initiated_at` (when whoever began the command did,
unix seconds with fractions) and `sent_at`; the bus, the catalog and the UI log
the moments a request passes (`received`, `applied`, `replied`, `ui_painted`, ...)
into the dev store when developer mode is on. A **span** is the gap between two
of a command's log events, a **hop** the gap between a span's end and the next
span's start: docs/design/command-timing.md.

Every message has an `id` (v4 GUID). A reply is handed to the dispatcher
whatever the backlog (`deliver`), so it is never dropped even when broadcasts
are (best-effort). It goes to a Rust sender that waits (`call`) over a private
channel, and is also broadcast so the UI, the log and the Ctrl+Shift+M panel see
it.

- **Rust:** `bus().receive(topic, handler)` registers the receiver (a second
  receiver for the same topic panics at startup — a wiring bug).
  `bus().request(msg)` sends; `bus().call(msg, timeout)` sends and waits.
- **JS:** `Bus.request(topic, payload)` returns a promise of the reply. Under
  it, `bus_request` (@app/src-tauri/src/bus_bridge.rs) is a *synchronous* Tauri
  command (they run in call order, which is what keeps P-then-X in order) that
  only queues the request under a UUID the UI mints. The promise settles when
  the bridged `<topic>/done` or `<topic>/failed` broadcast arrives; no reply in
  10 s is logged, none in 60 s rejects (`ui/bus.js`). Nothing waits in Rust (the
  old `bus_await` is deleted). Rust's `bus().call` (a private reply channel) is
  only for callers that must wait, such as MCP tools: CONTRIBUTING.md §6b.
- **MCP** tools send the same requests the UI does (`photo_flag_set` →
  `photo.flag.set`), so there is one code path per change.

## A mutation, end to end (flags)

```
UI (P key) ── Bus.request("photo.flag.set", {paths, flag}) ──┐   paints at once
MCP photo_flag_set ── bus().call("photo.flag.set", …) ─────────┤
                                                        ▼
                  commands::execute (the commands' lane: one thread, FIFO across all of them)
                    enabled? → the row's run → Run::Ops(Change)
                    one catalog transaction (commands::apply_change):
                      apply the Ops, keeping only what changed
                      last_change[target] = msg id
                      history += {scope: library, msg_id, op, inverse, prev}
                    publish photo.flag.changed {changes, by: msg id}
                    reply photo.flag.set/done {changes}
                                                        ▼
    UI repaints from photo.flag.changed · sidecar drain wakes · log/panel record it
```

**All the commands share one lane** (`Bus::receive_lane`): one inbox and one thread,
so a change and an undo sent right after it are served in the order they were
sent. With a receiver per command an undo could be served first, find nothing,
and the edit would commit after it (audit MSG-2). The one long command,
`stack.reset` (it re-clusters a collection), is off the lane: it sends the lane
two quick steps (`stack.reset.begin` snapshots and forgets the kept stacks,
`stack.reset.finish` records the history entry) and runs the scan between them on
its own thread, so flags, renames and undo are served while it runs.

A row whose command applies and records its own change answers `Run::Done(reply)`
instead (`stack.set`, `stack.reset`, `develop.set`, `history.undo|redo`); `execute`
then only checks `enabled` and passes the reply on.


## Undo (JW's decisions, 2026-08-23)

- **Old state is recorded on the receiver end** (JW), in the same transaction
  as the change, so a change and its undo record can't disagree.
- **Conflict check by message id** (JW): each photo remembers the id of the last
  message that changed each field (`last_change`, keyed by photo *and* field so
  a Develop edit never blocks a flag undo). An undo applies only if every photo
  it touches still names the entry's message. Each recorded change also keeps
  the id of the message *before* it on that photo; undo puts that id back and
  redo requires it, so five changes to one frame unwind and rewind one step at
  a time. If a photo names anything else, something changed it
  since; the entry can never apply again, so it is **dropped and reported**
  rather than overwriting the newer change. (Dropping, rather than blocking the
  stack forever, is Claude's choice — reverse it if a stuck-but-visible entry
  reads better.) A sidecar seed that changes a flag stamps that photo
  with a fresh id, so neither an undo nor a redo overwrites it.
- **Undo is applying the inverse** (schema v15, #526). A history row holds the
  change as an `Op` (`crates/catalog/src/ops.rs`) and the `Op` that reverses it,
  plus per target the message id it had before. `history::step` is one function
  for every kind of change: check the message ids, apply the stored Op for the
  direction, and require that the Op it gets back (the inverse of what it just
  did) has the same effect as the one the entry holds for the other direction
  (`Op::same_effect`). That second check is what catches a change made outside
  the history (a re-cluster, a rename): the state is not what the step left, so
  the entry is dropped and reported, exactly as for a message-id mismatch.
- **Two histories** (JW): one for the **library**, one **per image** for
  Develop (scope `image:<path>`; see item 2 below).
- **Kept across restarts** (JW): the `history` table, newest 500 per scope
  (`HISTORY_CAP` — Claude's number, just a bound).
- **Ctrl+Z undoes the newest entry whoever made it** (JW: "whichever is less
  code"). Assistant entries are labelled ("Claude: Reject 12 frames").
- **Auto (draft) stacks are not undoable** (JW: fine). Draft stacks are not
  normally rebuilt (JW's correction).
- **No history panel yet, but on MCP now** (JW): `history_list`, `undo`, `redo`.
- Redo: Ctrl+Shift+Z / Ctrl+Y; any new change ends the redo history.

## Not done yet (in order)

1. ~~Stack edits and names~~ — done: `stack.set` (before/after snapshots of
   every touched stack; undo brings a dissolved stack back with its own uuid) and
   `stack.name.set` (names row + the stack's own name). Undo checks JW's message ids
   *and* that the stacks/name still look as the step left them, because
   re-clustering and Reset rewrite stacks outside the history. Also done:
   `stack.order.set` (2026-08-29: the collection's whole new order of stacks and
   loose photos; undo puts back every position exactly, fact `stack.changed`
   with cause `order`), `stack.cover.set` (pin/unpin, fact `collection.cover.changed`) and
   `stack.reset` (Reset to
   drafts — the whole collection's stacks recorded, so one undo brings every
   kept stack back; the legacy merge/split rule rows it clears are not restored, nor is the user's order of the loose
   photos: audit LIB-77, LOW). Its re-cluster is a registered task, "Re-stacking <collection>" (#458).
   The dead merge/split commands (#43) are deleted. Bus health: drops and slow
   deliveries are counted (`Bus::stats`) and the health monitor logs + publishes
   `bus/warning` when they rise.
2. ~~Develop → per-image history~~ — done 2026-08-23: every gesture (the
   existing `commitUndoSnapshot` call sites) sends `develop.set` with before +
   after; the receiver records **only the settings that gesture changed**, in
   scope `image:<path>`. Undo puts back and checks only those keys (plus JW's
   per-photo message id), so the colour profile — saved without an undo step —
   is never reverted by an undo nor blocks one. Ctrl+Z in Develop sends
   `history.undo {image}`; `develop.changed {path, edit}` carries the result.
   The in-memory stacks are gone; #81 is absorbed.
3. Colour labels, recycle (Recycle Bin already covers undo there), import
   (not undoable by design).
4. The history panel, when JW wants it — it reads the same `history` rows the
   MCP tool does.
5. ~~Bus health~~ — done (see item 1).
6. Undo feedback is the activity log only (no toast/pop-up) — a look-and-feel
   call left for JW.
