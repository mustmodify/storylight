# Startup notices, the progress checklist, and a startup preview menu (#966, #967)

Tech Lead, 2026-11-21. For Dev-2. Splash work, so inside JW's "only the splash" for today.

## What JW asked for

- 23: "If we're going to run longer than 5s we should at that point ( > 5s ) fade in a checklist of what needs to happen and
  where we are on it so the user knows whether progress is being made or whether the app is stuck and can ask questions
  about the slow step."
- 23c: on a machine busy with other programs, "we show a small card, "Machine is busy, so this may take a while. Consider
  closing other programs, since Storylight will slow down to avoid making the system worse." (or something like that.) In
  that case, the answer is time first, then below some other threshold, the animation. I leave it to you to decide what that
  threshold is."
- 22: "the splash is NOT a chore."
- Later the same day: "Let's create a card to communicate anything we want to communicate during startup (ie anything that is
  suboptimal) and let's create a temporary menu off the top nav where I can trigger startup and see various problems and how
  they are rendered."

So there are three parts: one notice card for anything less than ideal at launch; the checklist past 5 s; and a temporary
menu that replays the splash with each situation, so JW can judge how each looks without relaunching.

## 1. The startup notice card

One card under the splash's wordmark and status line, holding zero or more notices. A notice has:

- `id`, so a source can update or clear its own notice;
- `text`, one plain sentence;
- `detail`, optional, shown in the hover text;
- `level`, `info` or `warn`; warn gets the amber dot.

Rules:
- The card fades in (300 ms) when it gets its first notice and fades out when it has none.
- It has a solid background (#964): the field behind it must not show through.
- At most three notices show; a fourth replaces the oldest `info` one.

The API on the page is `SLLoading.notice({ id, text, detail, level })` and `SLLoading.clearNotice(id)`. Backend notices come
with the progress poll (part 3), so a backend source needs no new channel.

The first notices. **Their words go to JW before they land**; these are drafts:

| id | when | draft text |
|---|---|---|
| `busy` | other programs are using the machine (part 4) | "Your computer is busy, so this may take a while. Closing other programs will help: Storylight is slowing down so it doesn't make things worse." |
| `catalog-rebuilt` | #949 set the catalog aside at this open and is rebuilding it | "Last time the catalog failed its check, so Storylight set it aside and is rebuilding it. Your photos are not touched." |
| `drive-offline` | a drive holding collections isn't connected | "Drive M: isn't connected. Its collections will show when it is." |
| `first-gpu` | the GPU programs are being compiled with no cache (until #969 lands, every launch; after it, the first launch on a new driver) | "Getting the graphics ready for this computer. This happens once." Show only if #969 makes it true. |

A step that is slow is not a notice: the checklist shows it (part 2).

## 2. The checklist, past 5 s

If the splash is still up 5 s after it began, a checklist fades in under the status line, one line per load step:

| step | source | done when |
|---|---|---|
| Opening the catalog | backend (the startup worker) | `startup_done` |
| Reading Home | page | home_data answered |
| Drawing Home's first pictures | page | the visible tiles' pictures have loaded (or failed) |
| Getting Develop ready | backend (`splash::loaded`) | the viewport is made. Listed only while store question 204 is 24a. |

Each line shows its state with a small mark: waiting (hollow), running (the pulsing dot the status line uses), done (tick),
or failed (amber), plus its time so far ("4.2 s"). A running line's hover text says what it is doing and why it can be slow.
For example, Opening the catalog: "Checking the catalog is intact and bringing it up to date; slow after a crash or on the
first launch of a new version." Those words also go to JW.

The status line's cycling text stays above the checklist.

## 3. One progress poll instead of `splash_loaded`

Replace `splash_loaded` with `splash_progress`, which is async, lock-free and takes no managed state, so it passes the gate's
NOW list:

```json
{ "steps": [ { "id": "catalog", "state": "done", "ms": 62 }, { "id": "develop", "state": "running", "ms": 3100 } ],
  "loaded": false,
  "notices": [ { "id": "busy", "level": "warn" } ],
  "others_busy": true }
```

- The page polls it every 250 ms from the start. It is cheap: atomics and a short Vec behind a Mutex in splash.rs, set by the
  startup worker, the viewport's `LoadWork` and the health sampler.
- `loaded` keeps today's meaning.
- Notice *text* lives on the page (one table, the words JW approves), keyed by id. The backend sends ids and any argument,
  such as the drive letter.

## 4. A busy machine: time first, then the animation (#966)

This replaces #136's rule, which froze the splash on the second health sample under 1.5.

- **Busy means other programs.** The health sampler already reads system CPU. Add Storylight's own process CPU (sysinfo
  reports it per process). `others_busy` means other programs' share was over 70% of the machine, averaged over the last 3 s.
  Our own launch work does not count: it already yields (below-normal priority, chores held).
- **Time first:** while `others_busy`, the `busy` notice shows and the load work keeps its lowered priority. Nothing else
  changes; the splash simply lasts longer.
- **Then the animation**, below a harsher threshold, which is the splash's own frame rate. If the median frame gap over the
  last 2 s is over 100 ms (under 10 fps, visibly choppy), the field eases to its still over 0.6 s: a still looks better than a
  stutter, and it stops drawing. If it is back under 40 ms for 2 s, it resumes. This threshold is measured where the problem
  shows, so it needs no guess about scores.
- Remove "A chore, by the four principles" from ui/loading.js (lines 4 and 369) and #136's text. The splash is decoration on
  the load work, not a chore (#968 will name it).

## 5. The 14 s limit (a question for JW, not decided here)

JW didn't know about it, and with a checklist it may not be wanted. The Tech Lead's recommendation, to ask him as one
question:
- no fixed limit while any step is still moving;
- a step with no progress for 30 s turns amber and shows "Continue without it" on its line;
- the startup worker's own failure keeps today's error and OK button.

Until he answers, keep 14 s.

## 6. The temporary "Startup" menu

A menu in the top nav, labelled "Startup", shown only while this work is being judged. It is temporary: remove it when JW
says the notices are right, and track that in the todo. Each item replays the splash over the running app with one situation:

- Normal launch
- Busy machine (the `busy` notice; the splash runs 9 s)
- Slow step (the checklist appears at 5 s; "Getting Develop ready" runs to 11 s)
- Stuck step (a step with no progress; shows what part 5 would do, once JW has answered)
- Catalog rebuilt (that notice)
- Drive offline (that notice, naming M:)
- Choppy machine (the frame-rate threshold trips; the field eases to its still)
- Startup error (today's error text and OK, which here closes the preview instead of quitting)
- Reduced motion
- No worker (the page-thread fallback)

How it works:
- The splash's markup moves into a `<template>`. At launch it is stamped once, exactly as now, so the first paint is unchanged.
  Check that the still still paints before any script file: the stamp must happen in the inline script inside the splash's
  host, or keep the live markup and clone it into the template at load.
- loading.js's page part becomes `startSplash(source)`. At launch, `source` is the backend: `splash_progress`, `splash_done`,
  `splash_shown`. In the preview, it is a scripted source that plays the situation's timeline.
- A preview calls no backend command: no splash_done, no log_ui, no health. It ends with the normal outro, or on Esc or a
  click.
- The worker is made fresh for each replay and ended after it.

## Tests (ui-smoke and boot)

- Each preview item renders what it says. Use virtual time for the timeline, and check the card's and checklist's text and
  states.
- The notice card: a fourth notice replaces the oldest info one; the card's background alpha is 1.
- The checklist does not appear before 5 s, and appears at 5 s with the steps' states from `splash_progress`.
- The busy notice follows `others_busy`; the still follows the frame-gap rule and resumes under it.
- At launch the first paint is still the CSS still before any script file. Keep the existing first-paint checks.
- The preview makes no backend calls.
- Launch logging (the hitches line, the end reason) is unchanged.

## Not in this plan

- #969 (compile once) changes what "Getting Develop ready" costs, not this design.
- Store question 204 (24a/24b) decides whether that step is listed.

## 8. Part 2 as built (Dev-2, 2026-11-21)

- `splash_progress` replaced `splash_loaded` (splash.rs: `Progress { steps, loaded, notices, others_busy }`, async, lock-free). The startup worker reports the
  catalog step and a `catalog-rebuilt` notice, the viewport's `LoadWork` the `develop` step; the page adds "Reading Home" and "Drawing Home's first pictures".
  `loaded` no longer holds the splash (JW, 24c, 2026-11-21: a launch waited 14.4 s on a 6.9 s viewport start while Home was ready at 5.5 s): the splash
  ends once Home has drawn and 5 s have passed; the 14 s limit stays as the safety if Home never draws.
- The busy rule: `crates/metrics` `Monitor::cpu_shares()` gives the machine's busy share and this program's own; the health sampler feeds the difference
  (other programs' share) to `splash::BusyWindow`: over 70% averaged over 3 s, at least two samples.
- JW's ruling (236): "busy" and "catalog rebuilt" fade 2 s after they finish; "drive offline" stays until he clicks OK, and then as a small card over Home
  after the splash (`slCarryOverHome`). The Startup menu shows both (Busy machine, Catalog rebuilt, Drive offline (needs OK)).
- The ease to a still (loading.js `makeCalm`, inside the field program so a worker has it): median frame gap over 2 s above 100 ms (8 frames at least) eases
  the field to a still over 0.6 s; under 40 ms over 2 s resumes; in between it stays as it is. It replaces #136's second-health-sample rule. A still field
  draws nothing and keeps timing empty frames. The launch log says "eased to a still Nx (resumed Mx)" when it happened.
- The splash's log lines go as a `bus_request` on `ui.log.add` (`log_ui` is no longer a backend command, so none of them reached the log before). The UI
  suite's command scrape now includes `inv(...)` calls.
- "A chore, by the four principles" is gone from loading.js; its header says the splash is decoration on the launch's load work.
- Not built: the Stuck step preview (waits for JW's answer to §5). The No worker preview is the page-thread drawing, which every preview uses.
