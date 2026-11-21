# Messaging review: the assumptions, questioned (#955)

JW, 2026-11-21: "We need to review messaging soon. I feel like there are some opportunities to make that more
efficient by questioning some of the assumptions you've made." He no longer remembers which ones he disagreed
with (213), so this questions every one on the evidence. How the bus works is @docs/design/messaging.md and
@docs/async.md; this file is what is wrong with it and what to change.

Facts are from main at 9a65e18d (after #945 and #921) and from JW's log of 2026-11-15: a full day, 291 minutes
with bus traffic, including the 21:49 freeze. His exe that day predates #945, so the page-side numbers are the
"before".

---

## What JW will notice, in one paragraph

The window froze because one kind of fact ("this photo was ranked") went out once per photo: 2,443 in the freeze
minute, and 1,137 in one second at 21:25. #945 fixed that one kind. The same habit, one message per small thing
and every message to everyone, is still everywhere else. The proposals below remove the habit, not just its
worst case, so the next sweep can't freeze the window with a different message.

---

## The assumptions

Each has where it lives, what was measured, and a verdict: **keep**, **change**, or **measure first**.

**A1. "A message is a lifecycle event, never per-frame spam" (crates/bus/src/lib.rs:95).** CHANGE.
Nothing enforces it. On 11-15 the bus carried `task/progress` ×12,371, `quality/ranked` ×5,828,
`health/sample` ×4,439, `task/started` ×3,824, `task/done` ×3,813 and `stacking/progress` ×3,116. Only
`quality/ranked` was per-item; the rest are lifecycle-shaped but far too frequent (A3, A4). The assumption should
become a rule the code checks: a declared maximum rate per topic (P1).

**A2. "Every backend message is bridged" (ui/bus.js:421; bus_bridge.rs:267, a `Filter::All` subscriber).** CHANGE.
The window gets everything with Backend origin. `task/started`, `job.throttle.*`, `health/sample` and
`stacking/alive` have no subscriber in ui/*.js outside the Ctrl+Shift+M panel, yet every one crosses into the
page and is dispatched there. The bridge should forward only the topics the page subscribes to, plus replies (P2).

**A3. "Background chores are tasks" (tasks.rs:153, 272).** CHANGE.
The `stats` chore started and ended 3,800 times on 11-15, about every 0.5 s while JW browsed. In 1,479 of those
runs it had 10 photos or fewer, often 1 to 5, taking 1 to 5 ms. Each run is `task/started`, up to four
`task/progress`, `task/done`, a `tasks://changed`, and two event-log lines: about eight messages for 2 ms of
work. A chore that keeps finding a little work is one long-lived task that stays open while it has work, not a
new task per crumb (P3). JW may notice the "1 task" chip flickering today.

**A4. "Health is a transition, not a per-tick firehose" (docs/async.md:389; health.rs:196).** CHANGE.
`health/sample` is published only when the band changes. On 11-15 the band changed 4,351 times in 12,780 samples,
once every three samples, so the "transition" was effectively every tick. The band needs hysteresis: a band
changes only after it has held for, say, 3 samples, or crossed a margin (P4). JW notices this as the System Health
chip flipping colour.

**A5. "The app log records every message" (bus_bridge.rs:279, the firehose).** CHANGE.
Every message writes a `bus backend · topic` line to the log. That is most of a 6.7 MB day. 818 log writes were
slow (`perf log write … stderr 72 ms`). Yet it is the only per-topic rate record there is. Replace it with a
once-a-second line of counts per topic ("bus 1s: quality/ranked 42, task/progress 6 …"), and keep the
per-message line behind the dev setting for debugging (P5). Smaller log, fewer slow writes, and the rate metric
this review had to reconstruct by hand.

**A6. "Drop the newest broadcast past 4,096 queued" (lib.rs:99, 799).** CHANGE.
When flooded, the bus silently drops the newest fact, which is the one most worth keeping. "Delivery:
best-effort; drops when flooded" (messaging.md:33) is the documented contract, but which message goes should
follow the topic's kind: a replaceable topic keeps its newest copy, and a must-deliver topic is never dropped.
Never measured hitting the bound (the `dropped` counter exists; read it in P5's line).

**A7. "All subscribers share one dispatcher thread" (lib.rs:31, 466).** MEASURE FIRST.
A slow callback delays every other subscriber. 11-15 logged "slow subscribers" 11 times, all around the freeze.
The fix may be just P2 and P3 (fewer messages), or moving a named slow subscriber to its own lane. Decide after
P5 gives per-subscriber timings.

**A8. "Coalescing lists live in the bridge" (bus_bridge.rs:48, 98, 133: REPLACEABLE, REPLACEABLE_PER_FOLDER,
DROPPABLE).** CHANGE.
What a topic is (a fact, progress, replaceable, droppable, how often it may go out) is written in three lists in
one file, two more gates elsewhere (tasks.rs's 250 ms, work.rs's 250 ms), and prose in two docs. Topics aren't
registered at all (lib.rs:218), which is how a ui-only change once added a topic and turned main's tests red. One
topic table should hold it all (P1).

**A9. "The page dispatches each message synchronously" (ui/bus.js:169).** KEEP, with buckets.
Each bridged batch is dispatched in a loop, one handler call per message. With P1 to P3 the batches are small.
JW's "both of those should accept messages in buckets" is done on the bridge side (16 ms batches, #945) and in
the heavy handlers (`quality/ranked`, `rendered/ready`, batched to 200 ms). What's left is to measure the page's
cost per batch (P5), not to rebuild dispatch.

**A10. "Requests are never dropped; replies by promise with a timeout" (lib.rs:29; bus.js:125).** KEEP.
A UUID per request, a reply settles its promise, a warning at 10 s, a rejection at 60 s, and a late reply is
logged. Nothing on 11-15 points at it.

**A11. "One receiver per request topic, its own FIFO lane" (lib.rs:543).** KEEP.
It keeps one user's actions in order (principle 3) and it panics on a second receiver, which catches mistakes.

---

## The proposals, ranked by what JW will notice

Each one is cheap to reverse: it is a table entry or a gate, with no data migration.

| # | Change | What JW notices | Size |
|---|---|---|---|
| P1 | **One topic table**, in crates/bus: each topic's kind (fact / progress / request), whether it is replaceable (per key), droppable, page-bound, and its maximum rate. The bridge, the bus's drop policy (A6) and the tests read it. A topic that isn't in the table fails a test. Replaces the three lists and the two private 250 ms gates. | Nothing directly: it stops the next freeze from a new topic. | hours |
| P2 | **The bridge forwards only page-bound topics** (P1's flag) and replies. | Less work on the page during sweeps: smoother scrolling while chores run. | an hour, after P1 |
| P3 | **A chore with trickling work is one task**, open while it keeps finding work, closed after 5 s idle. Its progress is coalesced (latest wins). | The task chip stops flickering; fewer messages everywhere. | an hour |
| P4 | **Health band hysteresis**: change after 3 samples in the new band. | The System Health chip stops flipping. | tiny |
| P5 | **A once-a-second count line** per topic, replacing the per-message log line (that stays behind the dev setting); bus `dropped`, slow subscribers and queue depths on the same line. | A smaller log, fewer slow writes. For us, the rate record that this review lacked. | tiny |
| P6 | Decide A7 (a lane for a slow subscriber) from P5's numbers. | Only if the numbers say so. | later |

**Order:** P5 first (it measures everything after), then P4 and P3 (small, visible), then P1 and P2 together.
Each lands on its own sha; the Code Reviewer schedules them.

**What to measure before and after,** on JW's machine, a normal session and one sweep: messages per second to
the window by topic (P5's line), the page's time per batch (a `ui.bus.batch` event: messages, ms), and the
"slow subscribers" count.

---

## Not proposed

- **Replacing the bus**, or a second bus for the page. The bus is fine; the traffic shape is the problem.
- **Changing requests and replies** (A10, A11).
- **History or replay** for late subscribers. Nothing needs it today.
