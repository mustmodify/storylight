# Forwarding bus events to Claude as MCP notifications (#241): plan, for the Tech Lead's OK

**Status:** plan, 2026-11-08 (Dev-3). Nothing is built. The plan stops at the questions in section 7.

## 1. What it is for

A Claude session doing a cull cycle (rank, group, grade) today has to poll: "ranks ready?", "grouping done?". The app already knows the moment these finish (`quality/ranked`, `stacking/done`, a task ending). The idea is that the app tells the session, once, when it happens.

## 2. What Claude Code does with a server's notifications (from its docs, fetched 2026-11-08)

- **Channels** (`notifications/claude/channel`) are the one documented way to put text into the model's context. A server declares `capabilities.experimental["claude/channel"] = {}`; each event arrives as a `<channel source="...">` tag; the terminal shows a one-line summary; events that arrive while Claude is busy are delivered together on the next turn. Documented at code.claude.com/docs/en/channels-reference.md.
- **It is a research preview and opt-in on Claude Code's side as well:** the server must be named in `--channels` at start; a custom server is not on the default allowlist, so it needs `--dangerously-load-development-channels server:<name>` (interactive sessions only, with a confirmation dialog; ignored under `-p` and the Agent SDK); Team and Enterprise need an owner to enable channels. A session that has not registered the server **drops events silently**, with no error to the server.
- **Protocol caveat:** a stdio channel server that negotiates MCP revision 2026-07-28 is not registered as a channel; the docs' answer is `MCP_PROTOCOL_NEGOTIATION=legacy` on the Claude Code side. Our relay answers `initialize` itself, so what it declares is under our hand.
- `notifications/message` (logging), `notifications/resources/updated` and `notifications/progress`: **not documented** as shown to the model or the user. Only `notifications/tools/list_changed` is acted on (the relay already uses it).
- No rate or size limit is documented for channel events.
- Not stated in the docs: whether a stdio server may write a notification outside a request. The channel example does exactly that (an event arrives from outside while no request is open), so it is the documented pattern, not a stated rule.

So: **channels are the only route worth building, they work only for a session started with the dev-channels flag, and nothing reaches any other session.** The feature is therefore opt-in twice: by the person starting Claude Code, and by the app (section 5).

## 3. Why the relay has to change

`crates/mcp-proxy` is lock-step: it writes one request and takes the next line as the reply, and `app/src-tauri/src/mcp.rs` says the app must never write an unsolicited line. So events cannot ride the request connections. Plan: **one extra pipe connection per relay, used only for events**, opened after `initialize` when the session opted in; the app writes JSON lines on it whenever there is something to say, and the relay copies each line to stdout as a notification. The request connections stay exactly as they are. The relay's `initialize` reply declares the `claude/channel` capability and an `instructions` string (what the events are and that they carry no file names) only when its own opt-in is on.

## 4. What is sent: an allowlist, never a denylist

A bus topic is forwarded only if it is on a list written for this, each with its own function that builds the text from the message. An unknown topic is never forwarded, so a new topic cannot leak by being added. First list (what a cull assistant waits for):

| Topic | Sent as | Carries |
|---|---|---|
| `quality/ranked` | "ranks are ready" | collection id, number of frames |
| `stacking/done` | "grouping finished" | collection id, number of stacks |
| a task ending (`task/...`) | "a <kind> task finished / failed" | the task KIND only (never its label, which can name a collection), ok or failed, a count |
| `photo.flag.changed` | "N flags changed" | collection id, counts of picks and rejects; coalesced (section 6) |

Never carried: file names, paths, captions, tags, collection names, people, thumbnails, or any payload field not named above. A test serialises every event and fails if it contains a path separator or a file extension.

## 5. Privacy and opt-in

- **Locked** collection that is not open: the event is dropped entirely, not even "something happened". Checked again **at send time** (the lock may have closed since the event), with `PrivacyState::is_open` and `Catalog::collection_privacy_all`, the same calls the tools use.
- **Sensitive** collection: dropped entirely, always (stricter than the tools, which let Claude read a Sensitive collection by id because the user marked it for Home and search only; the Tech Lead's rule here is that it never leaks).
- An event that names no collection (a task kind, health) passes only if it is on the list and carries nothing else.
- **Opt-in:** off by default. Two switches, both needed: a Settings checkbox "Let Claude hear about what happens in the app" (the master, kept in settings, off for a new install), and the session's own choice, which is the relay being started with the channel flag (`STORYLIGHT_MCP_EVENTS=1` in the MCP entry, plus Claude Code's `--dangerously-load-development-channels`). With either off the extra connection is never opened.
- The events connection is the same pipe, so it inherits the existing server check (only `storylight.exe` run by the same user answers) and the per-connection idle limit.

## 6. Rate limiting and failure

- One event per (topic, collection) per 5 seconds: the rest of a burst is counted and sent as "and N more" with the next one (a cull of 300 flags is one line, not 300).
- At most 12 events a minute per connection; over that, events are folded into one "N events held back" line per minute.
- The app side is a bounded queue (64) between the bus callback (which only enqueues: the bus says subscribers must be quick) and a writer thread per connection; when full, the oldest is dropped and counted. A write that blocks for more than 2 s disconnects that relay (a dead Claude session must never slow the app). No events are written before the session's `initialize` has completed.
- App not running: the relay has nothing to forward; it does nothing and reconnects with the request connections.

## 7. Tests (all without Claude Code, on temp data)

Privacy matrix: locked shut, locked open, locked then relocked before send, sensitive, normal, event with no collection. Allowlist: an unknown topic is dropped; every allowlisted topic's text contains no path or file name. Rate: coalescing and the per-minute cap with a fake clock; queue overflow counts. Relay: an id-less line on the events connection reaches stdout while a request is waiting on another connection and the reply still lands (the lock-step test stays green); opt-in off opens no extra connection. Disconnect: a writer that blocks is dropped, the app unharmed.

## 8. Slices

1. The relay's events connection and capability (crate `mcp-proxy`), with the lock-step tests.
2. The app broker: allowlist, privacy, rate, writer threads (`app/src-tauri/src/mcp_events.rs`), tests above.
3. The Settings checkbox, the skill's and docs' paragraph, and a real try in a session started with the dev-channels flag (JW's session, his yes first).

## 9. Questions for the Tech Lead

1. **Is a feature that only works for a session started with the dev-channels flag worth building now?** It is a research preview and may change; the alternative is to wait for the flag to go away, and keep polling meanwhile.
2. **Sensitive: dropped entirely** (this plan), or sent with the collection id only?
3. **The first allowlist** (section 4): anything to add or take out? For example `history.undo` events ("the user undid a step") were left out as noise.
4. **Locked and open (inside the unlock window):** events allowed, as the tools are (this plan), or dropped as well?
