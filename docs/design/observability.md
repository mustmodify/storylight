# Observability: seeing where Storylight's time goes, and why it feels slow

Status: plan, 2026-10-11 (Tech Lead). JW: "learn from the web about observability and … make sure we were doing a
good job … now, you learn and plan." This follows his Efficiency-tab screenshot of the same day: end to end median 3.1 ms,
95th 335 ms, worst 5.6 s. Work items are todos; #761 is the first.

## 1. In plain English

Today Storylight times every command that crosses its bus, end to end, and writes text logs. That's a good start, and it
already found today's problem: replies sometimes wait seconds to reach the window. But it only sees commands. It can't
say what the app was doing when the window froze, it doesn't watch the window's own thread, and it doesn't watch the
web page's frames. Apps that do this well watch three things: the requests, the main thread, and the frames. They keep a
short recording of everything that can be opened as a timeline when something was slow. This plan adds those, in order,
each one measured before anything is fixed.

## 2. What good practice says (sources at the end)

1. **Watch the main thread with a watchdog.** A background thread posts a tiny task to the UI thread on a tick and
   times how long it takes to run. Over a threshold, it's a "hang", recorded with what was running. Sentry, Embrace and
   Bugsee all work this way. The thresholds in use are about 250 ms (Apple's guidance, used by Embrace), 1 s and 2 s;
   start low on internal builds and tune.
2. **Fully vs partly blocked.** A thread that paints nothing is a different problem from one that paints a few slow
   frames. Record which.
3. **Measure frames, not just tasks, in the web page.** Chrome's Long Animation Frames API (LoAF; Chrome and Edge 123+,
   so WebView2 has it) reports any frame whose render was delayed more than 50 ms, with the scripts behind it. The
   older Long Tasks API misses frames made of several short tasks and can't name the script.
4. **Tail latency, never averages.** Report percentiles from the raw values or a mergeable histogram (HdrHistogram).
   Percentiles can't be averaged. Beware "coordinated omission": a stall that delays when the next measurement starts
   hides itself.
5. **RED per command** (Rate, Errors, Duration), and traces to explain the Duration.
6. **Spans, recorded cheaply and viewable as a timeline.** In Rust that's the `tracing` crate. A layer such as
   `tracing-chrome` writes Chrome trace JSON that opens in ui.perfetto.dev. An OpenTelemetry bridge exists but needs a
   collector, which we don't want on JW's machine.
7. **A flight recorder.** Keep the last few minutes of spans in a bounded in-memory ring. Write them out only when
   something was slow, or on demand, so the cost is near zero the rest of the time.
8. **Never do blocking work on the UI thread.** In Tauri 2 a plain sync `#[tauri::command]` runs on the main thread.
   Mark it async or use spawn_blocking for anything that can take time (CONTRIBUTING §6b already says this).
9. **Know the platform's throttling.** WebView2 throttles timers when the controller isn't visible, and can suspend a
   hidden page. Record visibility and focus with each measurement, so throttling isn't mistaken for our bug.

## 3. What we have, measured against that

| | Have | Gap |
|---|---|---|
| Requests (RED) | command timing (command-timing.md): every bus command stamped from key press to paint, median/95th/worst, graphs, CSV | No error rate shown. Sync tauri commands and non-bus work (thumbnail decode, analysis passes, viewport) are invisible |
| Main thread | nothing | the biggest gap: today's 2-3 s stalls show up only indirectly, as a slow "bridge" hop in both directions at once |
| Web page frames | ui paint span per command | no LoAF/long-task record, so a slow frame not caused by a command is invisible |
| Timeline of one slow moment | "newest requests" bars for commands | can't see what else ran in those seconds |
| Logs | applog text, daily rotation, perf lines with budgets | not tied to the timing store; ui.log.add itself goes over the bus (adding the traffic it reports) |
| Context | none | window focus/visibility, idle time before the input, background passes running |

## 4. Plan, in order (each: measure, post the numbers, then fix what they name)

**O0. The likely cause of today's slowness, found while planning (#761 A, high, first).** The Code Reviewer's read-only
analysis (board 1158) matched every slow moment today to a "slow subscriber" warning. The bus's one dispatcher thread
writes a log line for every message, and applog writes each line to stderr first, on the calling thread. JW's debug
build has a console window, so a stuck console write, or one paused by a selection, stalls the dispatcher. The same
thread also waits on a synchronous emit to the window. Fix: logging goes through a writer thread and never blocks the
caller, the window hand-off gets its own batching thread, and the stats name the slow subscriber. Confirm first by
timing the stderr write.

**O1. Main-thread watchdog plus named main-thread work (#761 B, if stalls remain after O0).** The watchdog posts to the window thread every 100
ms and records stalls over 150 ms (start, length, fully or partly blocked, focus/visibility, idle time before). Every
sync tauri command and main-thread callback we own carries a timer that names it when it takes over 50 ms. The
Efficiency tab gets a "window thread stall" row and marks stalls on the over-time graph. Exit: after a day of JW's use,
every stall over 300 ms has a name, and the top cause is fixed.

**O2. Web page frames (LoAF) and input timing (#762).** Also start the clock at the input: the Event Timing API gives
each key or click's input delay and its time to the next paint, joined to the bus request by interactionId. Headline:
inputs over 200 ms to paint per hour (INP: good ≤ 200, poor > 500). A PerformanceObserver for 'long-animation-frame' (fallback 'longtask') records frames
over 50 ms with their script attribution, input delay and render time, into the same store as one more row. This tells
a JS-side freeze (our rendering) from a Rust-side one (O1).

**O3. Context on every measurement.** Each command and stall row carries: window focused and visible, seconds since
the previous user input, and which background tasks were running (the task system already knows). That answers "is it
the first press after idle?" and "was a quality pass running?" directly in the table, with filters for them.

**O4. Flight recorder plus timeline.** Adopt `tracing` spans in the hot paths: command handlers, the writer, decode,
thumbnails, the viewport and the background passes. Keep the last 2 minutes in an in-memory ring (no file, no network).
When a stall (O1), a long frame (O2) or an end-to-end over 500 ms happens, write that window out as a Chrome-trace JSON
file next to the dev store, and link it from the Efficiency tab's row. It opens in ui.perfetto.dev. Our own command
stamps go in the same file as spans, so one picture shows everything that ran during the slow moment.

**O7. Queue depth on every queue (#765, high).** JW: "The question is 'how many messages are waiting in line?'"
Every queue (the bus dispatcher, each request lane, the writer, the UI bridge and the task throttle) gets a depth
gauge. Every message records how many were ahead of it, and the Efficiency tab charts depth over time per queue. That,
not the wait time alone, decides where more workers would help: a line that grows behind one busy worker needs another.

**O5. Errors and rates.** The Efficiency table gets a count of failed requests per command and requests per minute,
completing RED. Percentiles stay computed from raw values (we keep them all; no histogram needed at this volume).

**O6. Housekeeping.** ui.log.add stops going over the bus: one direct log call, batched per frame, so logging doesn't
add traffic or show up as slow commands. The dev store keeps 14 days and then prunes.

## 5. What we deliberately don't do

- No OpenTelemetry collector, no cloud service, nothing sent off JW's machine.
- No always-on sampling profiler. Windows' own tools (WPR/WPA) are for a dev chasing one named problem; the flight
  recorder covers the everyday case.
- No alerts or budgets beyond applog's existing perf lines. We look at the numbers; we don't page anyone.
- More parallel workers: deciding needs queue depth (O7), not wait times alone. What we know now is that the request
  lanes and the writer show about 0 ms of waiting, while the dispatcher has one thread for every subscriber and does
  back up. #761 A gives the window hand-off its own worker.
- Batching was looked at the same day. Batching commands doesn't fit, because the slow cases are isolated presses. But
  batching the hand-off to the window does: the bus's single dispatcher thread waits on a synchronous emit to the
  webview, so a busy window holds up every message. #761 part A fixes that first.

## 6. Order and size

O1 first: it targets today's felt slowness, a dev for half a day plus a day of JW's normal use. O2 and O3 next, a couple
of hours each, same store and same tab. O4 is the largest, about a day; do it after O1 to O3 show what to span. O5 and
O6 are small and fit wherever. Each lands with fail-first tests as the todos say.

## Later, from the Code Reviewer's research (board 1154), not yet planned

- USE per resource (busy %, queue depth, oldest item's age) for the writer, the bus, the background queues and tokio.
  Queue depth is O7; busy % and oldest age join it when O7 lands.
- tokio runtime metrics and tokio-metrics' scheduled duration if async work shows up in the timelines.
- wgpu-profiler GPU scopes (TIMESTAMP_QUERY) for viewport and render time.
- Dev-only tools for one named problem: Tracy (on demand), tokio-console, WPR/WPA with Microsoft's WebView2_CPU.wprp
  profile for unknown blockers (context-switch wait chains), and the CDP tracing ring buffer.
- Panics lose their message in tasks, bus receivers, subscribers, decodes and render-fill; only render.rs and main.rs
  capture it. Fold that into #764, or Dev-1's download fix if it's general.

## Sources

- Sentry, app hangs (watchdog posting to the main thread; 2 s default): https://docs.sentry.io/platforms/apple/guides/macos/configuration/app-hangs
- Embrace, hang detection (about 250 ms, Apple's guidance): https://embrace.io/docs/ios/7x/automatic-instrumentation/hang-detection/
- Bugsee, hangs (main-looper ping): https://docs.bugsee.com/sdk/android/v7/issue-detection/hangs/
- Chrome, Long Animation Frames API: https://developer.chrome.com/docs/web-platform/long-animation-frames
- Gil Tene, coordinated omission: https://groups.google.com/g/mechanical-sympathy/c/icNZJejUHfE/m/BfDekfBEs_sJ
- Latency myths and HdrHistogram: https://bravenewgeek.com/everything-you-know-about-latency-is-wrong/
- RED method: https://www.connected.app/library/red-method-yonwnjl
- tracing-chrome (Chrome trace JSON, opens in Perfetto): https://docs.rs/tracing-chrome/
- tracing-opentelemetry: https://docs.rs/tracing-opentelemetry/latest/tracing_opentelemetry/
- Tauri 2 async commands keep the window responsive: https://dev.to/hiyoyok/rust-async-patterns-in-tauri-keeping-the-ui-responsive-while-rust-does-heavy-work-e9d
- WebView2 TrySuspend and visibility-driven throttling: https://learn.microsoft.com/en-us/dotnet/api/microsoft.web.webview2.core.corewebview2.trysuspendasync
