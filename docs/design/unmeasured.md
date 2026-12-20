# What we assumed and never measured

**For JW, via the Code Reviewer.** Tech Lead, 2026-10-04.

> "let's measure it. What else is an assumption and not measured?" (JW, after
> the render-fill hold while Develop is open turned out never to have been
> measured)

This lists every behaviour whose reason is a number nobody measured: holds,
waits, debounces, priorities, worker counts, caps, cache sizes, timeouts and
thresholds. It also lists the "this would be slow / jitter / starve" claims
that justify them. It covers DECISIONS-TO-REVIEW, the docs in docs/ and
docs/architecture, every design doc, STYLE.md, CONTRIBUTING.md and the code
(constants and the comments that justify them), at main 86548e1.

**What is not here:** anything whose own comment or doc cites a measurement (a
bench, runs and a median, a probe's numbers). Much of the code does cite them:
DECODERS, TILE, SINK_ROWS, the catalog chunk sizes, LANDING_WINDOW, the
neighbour-beside-open choice, the ONNX threads, the queue and scan benches. The
gaps mostly sit next to measured values.

**Already given to JW** (the Code Reviewer's nine, not repeated below):

- the render-fill hold while Develop is open;
- cold builds alone and the build-lease caps;
- the re-measure time on 24k photos;
- Synchronize on the real E:;
- #692(b) on a cold disk;
- Auto fitted on 8 photos;
- vibes tested on 1;
- the slider ends;
- dark-corners on a sample.

**How to read a row:** where it lives · the claim · what it costs JW if it's
wrong · how to measure it. Every measurement is hours of builder time, not days.
Several rows share one measurement (noted as "same run as ..."). Rows marked
**JW** need his eyes or his labels: everything else a builder measures alone.

## Measured (Dev-3, 2026-10-04)

**#1 The splash's 5 s minimum.** JW's own logs, process start to the first Home view, 13 launches
(2026-09-20 to 10-04): median **1.6 s**, range 0.7-6.6 s, **12 of 13 under 5 s**. So the hold is pure
wait on almost every launch: about 3.4 s lost at the median (ui/loading.js `MIN_MS`). The one slow launch
(6.6 s) was already past it. Proposal: drop the minimum to about 1.5 s (enough for the words to be read once);
keep `MAX_MS`. Caveat: the log's Home view is just before `SLLoading.finish()`, within a few ms.

**#2 preview-view's 260 ms per click.** The OS double-click time on JW's machine is **500 ms**
(`GetDoubleClickTime`, registry `DoubleClickSpeed` 500). The hold is about half of it, so a double click
slower than 260 ms opens preview-view first and then lands a second click on the moved drawer; every
single click opens 260 ms late. Real click gaps are not logged, so the gap distribution is not measured.
Proposal: read the OS value for the wait (500 ms, 240 ms slower for every open), or open at once and let
the double click close it again. That is JW's call: the first is correct and slower, the second is fast
and needs a first-click open that a double click undoes without a visible jump.

**#8 The histogram's 150 ms wait.** `crates/pipeline/examples/histogram_every_frame.rs`, RTX 2060, a
45 MP frame, the heavy-slider drag of thread_probe, 900 frames per row, window thread:

| | frame p50 | p95 | p99 | max | frames over 16.7 ms |
|---|---|---|---|---|---|
| render only (today) | 0.72 ms | 1.10 | 2.97 | 8.4 | 0 of 900 |
| render + readback every frame | 4.65 ms | 5.49 | 5.82 | 6.3 | 0 of 900 |
| render + readback every 3rd frame | 0.75 ms | 5.45 | 6.81 | 9.7 | 0 of 900 |

The readback alone is 4.2 ms (p95 5.0). The old "too costly" reason is stale, as the doc said: even a
readback after every frame keeps the whole frame under 6.3 ms, a third of a 60 Hz frame. Proposal: ask
for the histogram every 3rd frame during a drag (or after each frame, with the 150 ms wait as the
trailing update); `develop.js` `scheduleHistogram`. The 500 ms retry (up to 20 s) is for a shader still
compiling and was not touched.

**#3 Machine-health knees (partly).** The logs hold no raw CPU, memory or GPU numbers, only the bus topics,
so the knees themselves are not measured. What the logs do show is what the red band costs: across
2026-09-20 to 10-04 queued jobs logged `job.throttle.waiting` (always band red) **924 times**, waiting a
total of **1.8 h**: p50 3.0 s, p90 16.5 s, p99 52 s, max 237 s. Nothing says whether the machine was really
struggling during those waits. Proposal: log the raw numbers and the arrow latency beside each wait (a
`health/sample` payload line in the app log), then place the knees where latency rises; no number change
until that run.

**#4 The orange and red sleeps.** `crates/library/examples/trickle_bench.rs`, 40 raw frames of Gertrude
Award Ceremony through the work queue's 5 workers at the lowest thread priority (the app's setting), each
job sleeping 0, 50, 200 or 500 ms first; beside the pass a "foreground" task at normal priority (a measure
of 8 frames the pass does not touch, one after the other) stands in for the user. Cold analysis cache for
every run. Idle machine, foreground alone 377 ms a frame:

| sleep before each job | pass | foreground while it runs |
|---|---|---|
| 0 ms | 4.0 s | 445 ms (+18%) |
| 50 ms | 4.5 s | 493 ms (+31%) |
| 200 ms (the orange trickle) | 5.6 s (+40%) | 467 ms (+24%) |
| 500 ms | 7.9 s (+98%) | 469 ms (+24%) |

With 10 busy normal-priority threads beside everything (foreground alone 529 ms): pass 15.9 / 15.3 / 17.6 /
19.4 s; foreground 689 / 691 / 690 / 669 ms (+30%, +31%, +31%, +27%). So the sleep does not ease the
foreground: its slowdown while the pass runs is +18-31% at every sleep, and no longer sleep helps (the
differences are inside the noise of 8 probes, one run each). What it costs is the pass: +40% at 200 ms on an
idle machine, +11% under load, and +98% at 500 ms. The workers already run at the lowest thread priority,
which is what lets the foreground through. Caveats: a CPU-bound proxy on one machine (memory, the GPU, the
disk and fan noise are not measured), one run per row. The import's 200 ms and 500 ms paces (`pace_for`) are
the same sleep, but not run here: an import hashes files, a different load. Proposal: take the orange
trickle off the queue's CPU-bound jobs (keep the red hold, which stops work), or cut it to about 50 ms;
then confirm with the import under the same bench before touching `pace_for`.

**#6 The raw check's wait.** Eight completed `raw check DONE` passes with raws to read, 2026-09-20 to
10-04: they all finished; none was starved. But they are slow per raw: Witchy 131 raws in 482 s (3.7 s
each), Sunrise 52 in 392 s (7.5 s), Elk Falls 9 in 73 s (8.1 s), 1-4 raws in 3-6 s each, against a raw
decode of well under 1 s. Most of each raw's time is the wait, not the work. Proposal: shorten the wait
once the quality pass ends and only keep the hold while the user is in Develop or the health is not green;
measure the per-raw split (wait vs decode) with one logged line per frame first.

**#7 The 2560 px render (monitor part).** JW's primary screen is **3840x2160 at 175%** (AppliedDPI 168;
the window sees 2194x1234 CSS px); the second is 1920x1080. A full-view or preview-view of a photo that
fills the primary screen is 3840 physical px across: the 2560 px render is stretched **1.5x** there.
Whether it is visible is JW's blind A/B at 2560 and 3840 (and the render cost at 3840, about 2.25x the
pixels, is not yet measured). Proposal: ask for the viewport's physical size, up to the photo's own size,
after that A/B.

**#9 Decode-ahead order.** JW's 2026-09-20 log, 2,068 opens, consecutive opens within 30 s of each other and one
frame apart: **1,443 forward and 237 back** (86% of one-frame steps are forward), plus 316 jumps (2+
frames). The time to the picture, p50 / p90: forward 132 / 206 ms, back 187 / 217 ms, jumps 192 / 574 ms.
Over 500 ms: forward 58 of 1,443, back **2 of 237**, jumps 51 of 316. So "I'm much more likely to go
forward" holds, and stepping back is only 55 ms slower at the median, not 0.5 s; the misses are the jumps.
Proposal: no change to the order; look at the jumps (the stack drawer and grid clicks) instead.

**#10 HDR bracket window.** JW's catalog copy, the 5,906 frames that have capture time and exposure
(about half of the 11,633; the rest still wait for the camera-info pass), grouped by camera serial and
time gap: sets of 3-9 frames with at least 1 EV span and three distinct exposures, **131 at the 2 s window and
131 at 6 s**. The sets that appear only at 6 s (4) are irregular auto-exposure drift (for example -3.65,
-4.29, -4.29, -4.65), not clean steps. At 2 s there are 10 more small chains of 0.67-1.0 EV, again irregular.
So in this catalog the 2 s window and the 1 EV minimum lose no real bracket. Caveat: it is a rough Python
chain, not `brackets::detect`, and the Estatoe set JW named is not in the catalog copy. Proposal: keep 2 s
and 1 EV; if long brackets matter, allow the gap to be 2 s plus the previous frame's shutter.

**#11 Eye cap (6 faces).** `crates/library/examples/eye_cap.rs`, faces found live (the Oak Chorus records
are not analysed yet), the first 40 frames of Asheville Oak Chorus Concert and of FSI Christmas Concert,
80 frames: **9** have more than 6 faces that count (all in the first Oak Chorus run, 8-10 faces each).
At the cap of 6 the eyes of 6 faces are read; at 20 all of them: **36 more faces** over the 9 frames. In
**5 of the 9** the larger cap finds a blink (an eyes score under 4.0) that the cap of 6 never reads
(for example 1 blink read against 3, and 2 against 4 or 5). The extra reading costs **+35 ms** a frame
(631 ms at 6, 666 ms at 20, about 5%), because only faces of at least 64 px are read at all. Caveats:
a score under 4.0 also covers held lids and looking down, which `eyes_call` does not penalise, so
"blink" here is "possible blink"; and whether any stack's winner changes is not measured (it needs the
rank run on re-analysed records). Proposal: raise `MAX_EYE_FACES` to 20 (the cost scales with the faces
actually there); then re-run `group_blinks --stacks` on the choir stacks to see the winners.

## The twelve I'd measure first

These are the ones JW feels most often, and they are cheap. The order is mine.

| # | What | Cost if wrong | Measure |
|---|---|---|---|
| 1 | The splash screen holds **at least 5 s** on every launch, even when the app is ready (ui/loading.js:209 `MIN_MS 5000`, "guaranteed reading beat") | 5 s lost at every start | log the ready time per launch; if it's under 5 s, the hold is pure wait |
| 2 | A single click waits **260 ms** for a possible double click before preview-view opens (ui/previewview.js:19); the Windows double-click time is 500 ms by default | every preview open is 260 ms late; slow double-clickers misfire | read the OS double-click setting; log real click gaps for a session |
| 3 | The machine-health score, which holds or slows every background chore, uses knees the code calls "a first calibration against one machine … refit before leaning hard" (crates/metrics/src/lib.rs:176-229, gpu.rs:207-218; task-system.md:536-555 "placeholders") | at red, grouping and analysis stop **with no time limit** on a busy but usable machine; or they run while the machine struggles | log the raw CPU/memory/GPU numbers next to Develop open and arrow latency through idle, a build, a video and a browser; put the knees where latency starts to rise |
| 4 | At orange every queued job sleeps 200 ms; an import sleeps 200 ms a file at orange and 500 ms at red ("mcp-lhf's choice") (tasks.rs:644-646, 693-698) | 4,000 photos is 13+ minutes of pure sleeping; a 2,000-file import gains up to 17 minutes, and nobody showed the sleep eases the machine | a 1,000-photo pass and a 500-file import under synthetic load at 0, 50, 200 and 500 ms: throughput against open latency |
| 5 | Stack winners: rank weights 0.60/0.20/0.12/0.08 ("initial guess", tuned on one burst) and sharpness buckets fitted to **6 labelled frames**, which the comment says read high ISO as too sharp (crates/library/src/lib.rs:1854; rubric/sharpness.rs:20, 40) | the wrong frame wins stacks, worst at high ISO (concerts) | **JW**: compare the winner with JW's pick on 20 stacks from stored records (no decoding), then 100 frames labelled across ISO |
| 6 | The raw check (raw-blown) waits before each frame while any grouping scan or analysis chore runs (async.md:148-150) | on a busy day it may never run, so frames stay condemned by the preview's blown area | log, over a day, the time from a quality pass ending to the raw check finishing |
| 7 | Full-view and preview-view ask for **2560 px** "(to be checked against the screen)", and the embedded preview is capped at 2048 px, "sharper than any viewport" (app/src-tauri/src/rendered.rs:15; crates/ingest/src/lib.rs:685) | soft full-view and previews on a 4K or HiDPI screen | the monitor's physical pixels in full-view; **JW**: a blind A/B at 2560 and 3840 |
| 8 | The histogram waits 150 ms after a change because "a GPU readback is too costly to do on every frame" (docs/app.md:606-608; ui/develop.js:2325). That reason is **stale**: the readback has been ~10 ms since #574(c) (CONTRIBUTING.md:611-614) | the histogram lags every drag for no reason | read back on every frame during a scripted drag; record slider frame time with `thread_probe` |
| 9 | Decode-ahead order (+1, −1, +2, −2, then two forward for one back) rests on "I'm much more likely to go forward", never logged (decodes.rs:96; wanted-list-decodes.md:69-75) | stepping back misses the cache: about 0.5 s waits | count forward and back steps in JW's existing timing log (the 1,893 steps used for #338); simulate the hit rate |
| 10 | HDR brackets must be at most **2 s** apart, but capture times are whole seconds and the Sunrise bright frame is a 4 s exposure; the Estatoe 4-frame set is already refused (brackets.rs:105-106; hdr-merge.md:118) | real brackets missed and split across stacks | run detection over the photo library and list the near-misses (gaps 3-6 s, spans 0.67-1 EV) |
| 11 | Eyes are read on at most the **6 largest** faces (subjects.rs:150 `MAX_EYE_FACES`), though best-of-stack's group-blink rule is meant to see every face | a blink on the 7th face in a group shot is ignored and that frame can win | rerun group_blinks on Gertrude and Oak Chorus with the cap at 20; count winner changes and the time cost |
| 12 | Claude's contact sheets are 30 tiles (docs/app.md:379), while SPEC.md:238 says 9-up or 4-6-up because vision models shrink an image to about 1.15 MP | Claude judges culls from tiles too small to see focus | compare Claude's sharpness picks on 9-, 16- and 30-up sheets against JW's labels (**JW**: the labels) |

## A. Waits the user feels directly (UI timing)

| Where | Claim | Cost if wrong | Measure |
|---|---|---|---|
| ui/loading.js:225 | the splash stops animating below a health score of 1.5, set by feel | animates on a loaded machine, or stops on a fine one | log scores during launches |
| ui/develop.js:2071 | edit save debounce 400 ms | edits lost on a crash, or too many catalog writes | count develop.set (step:false) per drag and the writer wait at 200/400/800 ms |
| ui/develop.js:2337 | histogram retry every 500 ms for up to 20 s | a missing histogram for 20 s after a hiccup | same run as #8 |
| ui/develop.js:1902-1903 | slider peek cache: 20 s, 12 edits | sliders not ready on a step back | log the hit rate on arrows and hovers |
| ui/develop.js:1940 | WRITE_SETTLE_MS 2000, "long enough for a slow drive" | an open waits up to 2 s, or reads a stale edit | log the save round-trip on E: and a USB card |
| ui/library.js:5430 | a held arrow opens after 150 ms of quiet | slow stepping feels laggy, or decodes frames it passes | log key-repeat gaps against deliberate taps |
| ui/library.js:5468 | hover peek after 120 ms rest | wasted reads, or sliders not ready | peeks against opens |
| ui/library.js:2928; concerns.md:59-61 | the stack drawer's frame is decoded after a 400 ms pause, with a 3-frame window | the drawer feels slow when stepping, or decodes are wasted | drawer dwell times from command timing; simulate 200/400/800 ms |
| ui/library.js:2956; async.md:352-353; per-photo-scheduling.md:79-81 | which stacks are visible is told to the queue 150 ms after scrolling stops | scores for the stacks on screen come late after a scroll | lag from scroll to the first Visible job |
| ui/renderfill.js:17-18 | tile render coalesce 200 ms; redraw after 800 ms rest | tiles flicker, or edits show late on tiles | repaints per second during a render fill |
| ui/palette.js:49-51; command-palette.md:140-155 | wide search after 1000 ms, implicit search after 250 ms | rows pop in while typing, or search feels slow (#697 sets 150 ms) | keystroke gaps during palette use; #697's bench |
| ui/fullview.js:26 | full-resolution window after 180 ms rest | a soft view lingers, or pans make repeat requests | deep requests per pan |
| ui/winnow.js:31-33; compare-view.md:122-125 | hold 300 ms (6 px slop) to zoom all frames | accidental zooms, or a sluggish hold | log press lengths of clicks against holds |
| compare-view.md:104-108 | Winnow pages of at most 8 (JW's "maybe 8") | frames too small on a laptop, or too few per page | **JW**: time a cull of a 50-frame burst at 6/8/12 |
| ui/library.js:1636 | "Waiting for other work…" after 1500 ms | a false "waiting" on a slow first count | the time to the first count |
| ui/library.js:1737 | live animation off above 60 stacks ("illegible anyway") | jank above about 30, or no motion needlessly | layout time at 30/60/120 stacks |
| docs/app.md:274-277; ui/library.js:1038; import-flow.md:86-88 | while importing, regroup after the first 10 photos and then at most every 2 s; tiles fade 200 ms, 50 ms apart | the grid reflows under the cursor every 2 s (a 1.2 s regroup once starved hover and drags), or stacks come late | import 500 files with a scripted hover and drag; frame times and regroup cost |
| DECISIONS:526-529 | sharpness and stats wait for the grouping reply; winners come "a little later" | trophies come late on a big folder's first open | open 3 never-seen folders with and without the wait: time to first stack and first trophy |
| DECISIONS:355-357 | the Technical card reads the raw header live: "it takes milliseconds" | the Info tab lags on each step from E: or a card | time `photo_shot_info` on 200 files, cold and warm, on E: and the card |
| DECISIONS:325-327 | max zoom 8× because "past 8× there is nothing more to see"; that reason went stale with the full-resolution window | too little zoom for checking focus | **JW**: check focus on 10 frames at 8× and 16× |
| DECISIONS:328-330 | a 6 px pane gap and a 1.5 px outline, "smallest that reads on a 4K display", judged on one display | outlines invisible or ugly at 1080p or 150% | **JW**: screenshots at 100/150/200% on 1080p and 4K |
| STYLE.md:157-161 | a collection's tile shape from up to six sampled thumbnails | the wrong tile shape (low) | compare against stored sizes on 50 collections |
| async.md:345-346 | at most four progress updates per task (20% steps) | a 17-minute pass looks stuck for minutes | count bus traffic at 1% steps on a 2,000-frame pass |
| async.md:359-360 | scan progress at ~12 fps | wasted repaint, or jerky progress (low) | UI frame time at 6/12/30 fps |
| app/src-tauri/src/library_cmds.rs:799-827; async.md:220-222; hdr-wp2-clustering.md:19 | the scan ticker every 80 ms; partial stacks at 400 ms and then re-clustered every 1.2 s, "cheap" | on 4k-10k frames each tick costs CPU and repaint | time the clustering at 1k, 4k and 10k frames |

## B. Background work: order, holds and machine health

| Where | Claim | Cost if wrong | Measure |
|---|---|---|---|
| app/src-tauri/src/work.rs:72; tasks.rs:598 | at red, no Collection or Background job runs at all (from the grade-letter rule, not a load test) | grouping and analysis stall on a busy but usable machine | a scan under synthetic CPU load at 60/75/85%: time to stacks and open latency (same run as top #3) |
| app/src-tauri/src/health.rs:31; async.md:136-139; task-system.md:499-503 | health is sampled every 1.5 s because "driver/sysinfo reads have real cost" (never timed) | chores run up to 1.5 s into red; a hold lifts 1.5 s late | time one sample; compare 250/500/1500 ms |
| task-system.md:496-498 | "the band is most of the hysteresis"; nothing more was added | chores flap stop/start around the band edges | count band changes per hour under a steady build |
| DECISIONS:313-319; async.md:140-141 | the "red for 15 minutes" banner | 15 minutes of stalled scores with no explanation, or banner noise | log red episodes over a day plus a build; plot their lengths |
| DECISIONS:311-312; metrics lib.rs:229 | disk red under 3% or 10 GiB free holds every disk and catalog-write chore | chores (the sidecar drain too) held far too early on a big drive, or too late on a small one | log disk use during a 2,000-frame scan and analysis |
| async.md:389-393 | the grouping scan runs unthrottled at red, "what the user is watching" | opening a big folder during a build may push the machine over (the 2026-08-23 lockups) | open a never-seen 2,000-frame folder during a cold build: band and UI latency |
| crates/library/src/work.rs:329; async.md:126-127; per-photo-scheduling.md:152 | queue workers = half the cores less one, at least two (5 here); the benches measured lane order, not the count | too many hurt the foreground, too few make scores late | queue_bench at 2/3/5/8 workers with stepping running |
| crates/library/src/lib.rs:535, 563, 585; async.md:176-182; task-system.md:378 | the index, chore and decode pools are cores/2−1 at below-normal priority "so an action thread always preempts it"; priority doesn't cover memory bandwidth or disk, and concurrent decodes ran 2-4× slower (DECISIONS:1343-1346) | opens slow down during scans despite the priority | time a Develop open with the pool idle and saturated (as `decode_contention`); EXIF pass time at 2/5/8 threads |
| crates/library/src/lib.rs:634 | the raw check uses 1 thread although its own probe found 2 faster (1.20 s against 1.64 s a frame); "the gentlest neighbour" is untested | raw checks about 35% slower than needed | open latency during the raw check at 1 and 2 threads |
| app/src-tauri/src/work.rs:224 | chores sort after every scan job of the lane ("grouping first") | badges arrive only after the whole collection is fingerprinted | time to first badge against time to stacks, both orders, 2,000 photos |
| app/src-tauri/src/work.rs:423-424 | the stats sink every 500 ms with a 5 ms gap ("200 can gather in well under 5 ms") | flag presses wait behind the batches | writer_hold at gaps of 1/2/5/10 ms, recording the flag-press wait |
| crates/catalog/src/lib.rs:1260 | 2 ms pause between bulk chunks (the sink above uses 5 ms for the same lock) | a flag press still waits through every chunk | writer_hold_bulk at 0/2/5 ms |
| app/src-tauri/src/resume.rs:24-27 | after launch, resume the 2 most recent collections, 20 s in | work restarts late, or collides with the first open | what the user does in the first 20 s; startup at 5 and 20 s |
| app/src-tauri/src/main.rs:2367 | catalog backup 45 s after launch | backup I/O lands on the first open | the backup's length and its overlap with opens |
| DECISIONS:403-409 | image-decoding MCP tools run one at a time across all sessions ("would crowd your machine") | Claude sessions queue behind each other for minutes | two sessions' `sheet_get` and render together and apart: wall time, CPU, memory, UI latency |
| DECISIONS:18-19 | one HDR merge at a time; a second is refused, not queued | batch-merging brackets means waiting and clicking again | two merges together and apart: time, peak memory, UI frame times |
| DECISIONS:1749-1756 | the import verify is held while the catalog drive is red, although reading needs no space | "Delete from card" not offered for hours when C: is nearly full (it hit 0 bytes on 2026-09-20) | count storage-red time in the health logs |
| DECISIONS:1762-1767 | the verify runs at lowest priority because blake3 "would compete with culling" (one core of twelve; disk I/O untouched) | Delete from card comes late, and the real contention (disk) isn't addressed | verify ~80 GB during scripted culling, at both priorities |
| DECISIONS:613; CONTRIBUTING.md:673-678 (planned) | job liveness: heartbeat every 2 s, timeout at 10 s | false timeouts on a cold E: re-send scans | the largest progress gap on cold scans of 3 big folders |
| app/src-tauri/src/pause.rs:16; ui/library.js:916 | pause lease 10 s, renewed every 3 s | a dropped resume parks a scan 10 s (low) | log renewal gaps under a busy UI thread |

## C. Decode, cache, memory and the GPU

| Where | Claim | Cost if wrong | Measure |
|---|---|---|---|
| decodes.rs:174; async.md:243-245; wanted-list-decodes.md:92-106 | the decode store may use 40% of available memory (JW's number; tests pin the formula, not the value); concerns.md:22-23 shows a lockup with 3 GB free | other apps page, or neighbours aren't ready | step through 60 frames with 8 GB and 2 GB available: paging, other-app lag, arrow latency at 20/40/60% |
| decodes.rs:674-684; wanted-list-decodes.md:108-114 | decoders = clamp(cores/4 × score/4, 1, 3); CR3 decodes are themselves parallel | three decodes slow the one JW waits for | decode_contention at 1/2/3 workers; arrow latency |
| decodes.rs:497 | photos beyond ±1 decode at below-normal priority | the +2 photo isn't ready on a quick double step | second-arrow latency with ±2 at normal priority |
| decodes.rs:269-272 | first-decode guess 100 MB; 1 GiB assumed available before the first sample (one R5) | the first plan after launch is wrong-sized | log the real first decode size per camera |
| wanted-list-decodes.md:417-424, 651-653 | a photo skipped on the card "runs its full 1.4-1.6 s … reasoned and not measured" | a held arrow on a card: 3 workers share 39 MB/s and the last open is slow | hold the arrow over 20 frames on the card; time the last open |
| previews.rs:30; compare-view.md:148-153 | Winnow decodes all previews, 4 at once, at "about 200 ms per 45 MP frame" (other docs measured 260-438 ms; parallel decodes slow each other, 467→761 ms) | opening Winnow spikes CPU and ~1 GB; the first hold-zoom waits | time to zoom-ready at 1/2/4 decoders on a 12-frame stack |
| previews.rs:78, 122; compare-view.md:136-141 | Winnow's face match 0.2 and registration limit 0.2; the doc asked for a measurement on JW's stacks that was never reported | zoom lands on the wrong face, or good frames shown "not matched" | zoom offsets and XOR on 10 of JW's stacks, good and failed |
| tasks.rs:357-359; async.md:429-431; per-photo-scheduling.md:409 | at most 4 cold thumbnail decodes at once | the first screen fills slowly, or an HDD thrashes | time 40 cold thumbnails at 2/4/8 on E: and the card |
| task-system.md:354-356 | "a thumbnail decode is ~10 ms", so it's never abandoned; measured cold fingerprints are 187-222 ms and preview decodes 438 ms | fast scrolling queues seconds of stale decodes | time a cold thumbnail; count stale ones on a fast scroll |
| async.md:68-73 | progressive thumbnails parked: "a frame costs tens of milliseconds" | grey tiles on fast scrolls through cold folders | p50/p95 of cold thumbnails on a never-seen 500-frame folder on E: |
| async.md:442-444 | cold-thumbnail bursts "~40-200 MB", accepted | swap on a low-memory machine with the decode store | private bytes opening a never-seen 1,000-frame folder |
| crates/ingest/src/lib.rs:861 | thumbnail cache 2 GB, "~45 KB a tile" | old shoots rebuild thumbnails | the real mean tile size on the full library |
| app/src-tauri/src/rendered.rs:18, 23 | render JPEG quality 88, thumbnails 82 | blocking in skies, or wasted cache | size and SSIM at 80/88/95 on 20 frames |
| crates/ingest/src/rendered.rs:28 | rendered cache 12 GB, "provisional" | renders evicted in a big library, or disk taken | the folder's growth per week |
| pipeline lib.rs:1559-1569; ui/fullview.js:23; DECISIONS:447-460; pipeline.md:361-372 | detail window margin 12.5% (20% in full-view: they disagree), 3% minimum, a 24 MP cap, reused up to 4×; "a rebuild … costs little time" | pans at 1:1 stall on rebuilds | count rebuilds per pan and time them at 6/12.5/25% |
| DECISIONS:439-442, 484-486; pipeline.md:177-179; export.md:29-30 | the Bayer plane stays in VRAM (~93 MB) instead of an "~100 ms" upload; noise reduction holds ~2 × 192 + 125 MB; 24 MP export tiles; only the RTX 2060 6 GB was used | refused windows or a lost device on smaller GPUs | time the upload; log VRAM while zoomed with NR on; one run on an integrated GPU |
| export.rs:24, 41 | the export engine kept 10 min; the full-view engine keeps its photo 30 s | GPU memory held in Develop ("not enough graphics memory"), or redraws | VRAM and re-export rate over a session |
| pipeline lib.rs:3353 | slider telemetry leaves out GPU time, "negligible at this resolution" | the latency numbers hide real GPU cost on Texture, Clarity, Dehaze | wgpu timestamp queries on those edits |
| task-system.md:91-92, 146; lightcraft-comparison.md:196 | on-screen changes are ~0.5 ms redraws, never queued; measured on the RTX 2060 before 1:1 windows and AI masks existed | slider lag on weaker GPUs | a slider tick at fit and 1:1 with masks, on an integrated GPU |
| DECISIONS:499-503 | masking uses Exposure plus gamma because the full grade "would cost a full grade per tap" | mask edges judged unlike what JW sees once tone moves | time the full-grade variant on a 4K pane |
| color-profiles.md:164-167 | colour profiles "tested on one GPU" | wrong colours on AMD, Intel or Mac | the GPU-matches-CPU test on an Intel iGPU |
| DECISIONS:1553-1563 | non-raw files refused above a 1 GiB decode, 1.5 GiB limit, from one 45 MP TIFF | a 16-bit panorama refused, or swap on 16 GB | open a 200 MP 16-bit TIFF; peak memory |
| masking.md:248; ai_mask.rs:29 | stored AI masks are fine because "LightCraft stores 288² logits, 10-30 KB"; ours are 1024 px, up to 8 a photo | develop rows of megabytes slow reads and sidecar work | row size with 1 and 8 AI masks |
| main.rs:864 | blank after 40 ms because "a store hit answers within a few ms" (the blank cost is measured, the hit time isn't) | the previous photo flashes, or the blank lingers | log decode-hit reply times |

## D. Judging photos: tags, rank, faces, eyes, objects

All need JW's labels except where noted. One labelling session can serve
several rows: 100 frames across three shoots (one high-ISO indoor, one
bright outdoor, one group), each marked sharp/soft, blown or not, faces
sharp/soft and eyes open/closed, people and objects present.

| Where | Claim | Cost if wrong | Measure |
|---|---|---|---|
| lib.rs:1658; docs/app.md:669-675 | develop-state tags (underexposed <60, overexposed >195, clip 5%, flat <40, high-contrast >75, key 60%, muted 0.10, vivid 0.35, cast 25): "first-pass" | wrong tags; searches like "underexposed" return the wrong frames | **JW** labels 50-200 frames; fit the cut-offs |
| rubric/tone.rs:38, 64, 81 | exposure penalties, contrast 30-160, colour index: "tuned by eye … not fitted" | the rank's exposure, contrast and colour terms misorder frames | correlate with JW's picks on 10 stacks |
| lib.rs:1889, 1903 | a missing sharpness counts 0.5, missing tone (0.6, 0.5, 0.4) | a half-measured frame outranks measured ones | count stacks whose winner changes with the fallbacks at 0 (no labels) |
| rubric/blown.rs:20-30; DECISIONS:735-738 | blown ends 0.25%→2.5% and 2%→10%, from one shoot's distribution; "does not separate" the frames it was meant to catch | snow and beach shoots penalised wholesale; winners decided by noise | blown_probe on 3 other shoots; **JW** labels 30-100 frames |
| DECISIONS:1311-1312; rawclip.rs:34 | raw clipping counted at 99.5% of white | raw-blown over- or under-counted, which moves the exposure caps | sweep 98-100% on the 324 flagged Witchy frames (no labels) |
| DECISIONS:1321-1331; rawcheck.rs:43 | "same exposure" within a third of a stop, so "a bracket's frames are never mixed"; but Canon brackets can step a third of a stop; "likely clipped" within 0.5 of grade | one clean raw wrongly clears a bracket's other frames | run at 1/6, 1/3 and 2/3 stop on a bracketed shoot against measured raws (no labels) |
| DECISIONS:793-799; subjects.rs:68; person-detection-trial.md:59-60 | person 0.4 (0.6 under 1% of the frame), "checked by eye on 12 frames"; a trial display choice that became production | far or small people missed (crowds), so no-people is wrong | precision and recall at 0.3-0.6 on the 55 annotated frames, then 100 more |
| DECISIONS:769-771; subjects.rs:134; person-detection-trial.md:119-122 | tiled-only faces kept at ≥0.8, "fitted to the frames it is judged on" | false faces on lace or leaves, or small real faces lost | hand-check tiled faces at 0.7-0.9 on Gertrude and Oak Chorus |
| docs/app.md:743-745; subjects.rs:118 | animal 0.5, things 0.75: "first guesses from a sample" (related to #691's hand corrections) | false or missed object tags | objects_probe on 100 labelled Safari and ceremony frames |
| DECISIONS:804-815; rubric/face.rs:71 | face rubrics (brightness, stops, left/right, spread, sharpness 30/5, person blown) fitted to two shoots' distributions, "not to labels"; face sharpness "the least sure" | face-soft hits 91 of 285 Gertrude frames; indoor and high-ISO ranks wrong | **JW** labels 40-100 faces across 3 shoots; refit |
| best-of-stack.md:88-90 | the face sharpness ramp ends at 800, borrowed from the whole-frame ramp | portrait winners decided by an unfitted ramp | fit on the labels above |
| eye-state-trial.md:52-56 | faces count from 2% of frame height; "judged" at 0.75 and 4% | small faces in group or wide shots never judged | sweep 2/3/4/6% over the existing 2,883-face CSV (no new labels) |
| best-of-stack.md:95-96; subjects.rs:148 | no eye reading under 64 px | blinks in small faces ignored | blink accuracy on labelled 32-64 px faces |
| DECISIONS:1187-1278; eye-state-trial.md:106-118; docs/app.md:727-732 | blink 0.7, mesh 0.5, BURST_GAP 1 s, HELD_RUN 3, HEAD_DOWN 8° (from 3 bowed faces); 48-52 labelled faces, "unverified in the app" | slower bursts never count as bursts; closed eyes win, or held looks get penalised | label eyes in 100 burst faces from 2 more shoots; rerun the probe |
| best-of-stack.md:103-114 | the crowd discount min(1, 4b/n), checked only as "winner changed in 4 of 5" | group winners chosen by the discount alone | **JW** judges those 5 stacks plus 10 more |
| vision/yunet.rs:23 | face overlap 0.3, "OpenCV's default" | overlapping faces in tight groups dropped | count group faces at 0.3 and 0.45 |
| mcp.rs:1094 | RANK_TIE 0.05, "scores this close are noise", from two examples | Claude calls ties winners, or the reverse | measure 50 frames twice; the rank's spread (no labels) |
| architecture/library.md:104-110 | sharpness thresholds "fitted to hand-labelled frames" (count not given), "needs recalibration" | see top #5 | top #5 |

## E. Grouping and HDR brackets

| Where | Claim | Cost if wrong | Measure |
|---|---|---|---|
| architecture/library.md:17-19 | distance = 64·(0.6·structure + 0.4·colour), weights asserted | stacks too loose or too split | grouping_sweep over 0.4/0.6/0.8 |
| lib.rs:136, 146, 1076, 1211; library.md:20-46 | gap 120 s, reach 12 (#580), 4× merge reach, NEIGHBOUR 6 (from one bug report), IDENTICAL 4; no post-#580 numbers are cited | too many small stacks, or bursts cut mid-action | stack_stats on Witchy and the concert at today's settings; **JW** marks boundaries on 3 shoots |
| concerns.md:77-78 | pass 2's time reach (8 min) never re-swept after #580 | revisits beyond 8 minutes stay split, or chains form | grouping_sweep at multipliers 2/4/8 on 3 shoots |
| SPEC.md:147; architecture/ingest.md:20-26 | the import event gap is one hour, from one card | two outings in an hour merge into one collection, or a long pause splits a shoot | scan 5 cards or folders at 30/60/120 minutes; **JW** judges |
| architecture/ingest.md:20-24 | import groups by file time because it's "orders of magnitude faster than EXIF"; EXIF is measured at 3.2 ms a file (~10 s for 3,000) | events grouped wrongly whenever file times lie, to save seconds | time the scan with EXIF and with file times on a 3,000-file card |

## F. The Develop look: fitted on one photo or copied from another app

| Where | Claim | Cost if wrong | Measure |
|---|---|---|---|
| ARCHITECTURE.md:186-204; pipeline lib.rs:797-803; pipeline.md:205-215 | sharpening (SHARPEN_GAIN 5.5) and colour noise reduction matched to Lightroom on **one R5 frame at ISO 800**, a 2400 px crop; fit view uncalibrated | other ISOs, cameras and fit view over- or under-sharpened | batch D exports, then the comparison on 5 more frames (ISO 100 and 3200, a 5D Mark III, fit view) |
| pipeline.md:146-147, 309-321, 497-498; DECISIONS:571-576 | the default look fitted from one R5 frame, applied to every raw; tone-slider weights tuned under the old gamma and not re-tuned; Dehaze scene white from four dumps | non-R5 raws open about a stop off; sliders behave unlike tuned | lr_calibrate on a 5D3 frame and 2 more R5 frames (#544's new data covers the R5 side) |
| lightroom-calibration.md:14, 42-44, 144-182 | negative Dehaze 0.22 "fitted on one photo and value"; Exposure, Clarity, positive Dehaze "already agreed" on one value; tone and colour tables from 2-4 R5 raws applied to every camera and profile | sliders differ from Lightroom on CR2s and other profiles | 2 CR2s at 3 values; 3 photos × 3 values for Dehaze and Clarity |
| pipeline lib.rs:1264-1268; pipeline.md:88-98 | base plane radius 1.5% and epsilon 0.35, "LightCraft's"; "about 60 ms" a load | halos or flat Highlights/Shadows; 60 ms on every open | a GPU timestamp; **JW**: slider strips at 0.75/1.5/3% |
| pipeline.md:419-424 | fit view "edit of the average" against "average of edits": "read from the code, not measured" | fit view doesn't predict the full-size result near highlights | diff fit-view against a downscaled full render on 10 frames |
| color-profiles.md:86-87 | the dual-illuminant solve "converges in two or three passes, capped at four" | mixed-light frames stop unconverged | log iterations and residual over 1,000 frames |
| export.md:88-90 | quality 100 exports "roughly 20-40 MB per 45 MP photo; measure it" (never written back) | exports fill a disk or crawl to USB | export 20 raws; list sizes |
| vibes-match-the-look.md:83-86 | about 1 s a photo, 200 photos in 3-4 minutes: "measure before promising" (built since) | batch apply much slower than promised | time 50 photos cold and warm |

## G. HDR merge

| Where | Claim | Cost if wrong | Measure |
|---|---|---|---|
| hdr.rs:50-54; hdr-wp3-spike-design.md:61-62 | clipped within 2% of white; crushed within 4σ, with σ from the darkest 1% because the R5 gives no optical black | shadow pixels misjudged: noise or flags | lens-cap dark frames at ISO 100 and 640 for the real σ |
| hdr.rs:54; hdr-wp3-spike-design.md:144-146 | ghost threshold 0.5 stop "to start", never swept after the mask changed | smeared moving leaves, or over-masking (28% on set 3) | sweep 0.3/0.5/0.8 on Sunrise 1-3 and Estatoe; **JW** picks |
| hdr.rs:124-125, 376, 493-496, 696, 739-772 | weight ramps; the wing-fit gates (set from 6 wings, one failed); E2's 0.80-0.96 cut-off (LightCraft's, measured on set 2); the noise-match constants | lost highlight detail, header-maths fallbacks, noise seams | fit stats over the 10 Estatoe and 5 Sunrise brackets; E2 on/off on 15 |
| hdr_regions.rs:26-43, 100; hdr-merge-spike.md:554-595; hdr-merge-plan.md:26 | region eligibility 20% clipped, 20% crushed, 25% moved, "the probe's own picks"; Include floor 15% | wrong reasons and regions on the merge screen; Include looks dead | **JW**'s choices on 5 sets; Draft share at 5/15/30% |
| ui/hdr.js:129-130 | the layout switch's ±10% hysteresis | the layout flaps (low) | a drag-resize test |

## H. Import, catalog and sidecars

| Where | Claim | Cost if wrong | Measure |
|---|---|---|---|
| landing.rs:20; import-flow.md:66-73; ingest.md:116 | landed files announced in 250 ms batches, so "a P press never queues behind" (measured for the stats sink, not import) | P/X lag during a fast import | writer wait for photo.flag.set during an 1,800-file import |
| ingest.md:30 | 1 MB copy buffer | import throughput | copy 10 GB at 1/4/16 MB |
| main.rs:2417; async.md:437-438; data.md:36, 211 | sidecar writes debounced 2 s, backstop 30 s | Lightroom sees edits late; a force-quit inside the window loses the mirror | sidecar writes per minute of culling at 0.5/2/5 s |
| catalog lib.rs:452-456 | busy timeout 5 s; 4 readers, "a handful covers" | thumbnails queue for a reader; a write fails after 5 s under a long pass | count reader waits during a scroll and a scan |
| catalog/checkpoint.rs:24 | checkpoint at 1 MB of log | the writer held too often, or the log grows | checkpoint time and writer wait at 1/4/16 MB |
| messaging.md:25; bus lib.rs:98 | broadcasts drop when flooded at 4096; "milestone traffic never comes close" | a dropped flag or stack change leaves the grid stale | read the bus's drop count during an import plus scan plus ranking |
| catalog lib.rs:370; messaging.md:108-109 | undo history keeps 500 steps per scope ("just a bound") | old undo steps vanish in long Develop sessions (low) | count history rows per scope in JW's catalog |
| data.md:244-246 | quick_check because integrity_check is "too slow for every open" | corruption missed | time both on a copy of JW's catalog |
| data.md:40 | logs pruned after 5 days | a bug reported a week later has no log | log MB per day |
| command-palette.md:171-174 | library_search is "LIKE … indexed, a few milliseconds"; a substring LIKE can't use an index (replaced by #697) | the elsewhere search lags on JW's catalog | #697's bench on a copy of JW's catalog |
| commands/models.rs:29 | model downloads need 20 GB free, "the same floor the build leases keep" | a user with 15 GB free can't download a few hundred MB | base it on model size plus a margin (no measurement needed) |
| DECISIONS:1142-1145 | serde_json float_roundtrip "about 2× slower, negligible here", app-wide | slower stats, EXIF and MCP replies | time photo_search and frame_list with and without |

## I. Timeouts and shutdown

| Where | Claim | Cost if wrong | Measure |
|---|---|---|---|
| render.rs:63; ui/bus.js:38-39; shell.md:51-53; command-timing.md:49 | a reply is logged slow at 10 s and given up at 60 s | a hung render leaves Develop frozen a minute; an awaited stack.set fails in the UI while the backend still applies it | reply-time distribution from command timing over a week, including an import |
| crates/bus lib.rs:106; command-timing.md:48 | handlers over 500 ms count as slow | noisy or missing warnings (low) | handler times from dev_timings |
| shell.md:56-58 | the render thread reads the histogram "only when nothing else is queued" | during a long drag the histogram never updates | a scripted 10 s drag; histogram update times |
| DECISIONS:625-631 | a photo that crashes the render thread twice within 30 s isn't reopened ("the 30 s are mine") | a slower crash loop keeps rebuilding the GPU device | fault-inject crashes at 5/20/40 s |
| main.rs:289, 1869, 1902; ui/develop.js:2104; DECISIONS:921-925 | exit waits of 2.5-5 s; build.ps1 waits 15 s for the app to close; "lanes drain 500 edits in well under a second" | a slow quit or lost edits; a build stopped needlessly | time exit with 1,000 dirty sidecars |
| main.rs:2184 | process lock wait 30 s | a quick relaunch hangs | time the exit backup on a large catalog |
| app/src-tauri/src/timing.rs:22-25 | the timing collector merges halves within 60 s (dev only) | lost UI halves (low) | count requests with no UI half |

## J. Builders' machine (dev only, beyond the known lease caps)

| Where | Claim | Cost if wrong | Measure |
|---|---|---|---|
| CONTRIBUTING.md:27-29, 111-112; landing-flow.md:130-131 | a lease is refused below 20 GB free on C: and worktrees are cleaned below 50 GB; a target folder is 10-100 GB, and C: hit 0 bytes | disk full mid-build | peak disk growth of cold and warm builds with measure-build.ps1 |
| landing-flow.md:176-182, 222-228 | two builds at once: "memory is not the constraint"; the doc's own two-at-once check isn't reported | JW's machine sluggish while two builds run | the doc's §4.3 run |
| CONTRIBUTING.md:155-156 | a batch run every third landing or after two hours | a regression sits on main longer | landings per day and red runs over two weeks |
| DECISIONS:904-908 | sccache 10 GiB because "C: has ~250 GB free" (stale) | dev disk exhaustion | sccache stats and folder size after a week |
| CONTRIBUTING.md:392-394 vs :51 | "a cold -j 2 build is ~13 min", measured 885 s (14.8 min) before tests | claims lapse mid-build | none: correct the text |
| CONTRIBUTING.md:278-282 vs app.md:398-399, DECISIONS:911-935 | check-in lapse 15 min in one place, "an hour" in others | builders disagree on when a claim lapses | none: pick one |

## K. Stale text to fix (no measurement needed)

- docs/app.md:606-608: the histogram's "too costly" reason (top #8).
- concerns.md:77 and hdr-wp2-clustering.md:20 still say distance 22 and
  MAX_STACK 12; the code is 12 and 8.
- DECISIONS:325-327: the 8× zoom reason predates the full-resolution window.
- DECISIONS:906: "C: has ~250 GB free".
- CONTRIBUTING.md:393: "~13 min" against the measured 885 s.
- compare-view.md:148-153: "~200 ms" preview decode against 260-438 ms
  measured elsewhere.
- hdr-merge-spike.md §5: the cloud-rim fringe guess, disproved in §9.
- command-palette.md:171-174: "indexed, a few milliseconds" (#697 replaces it).

## Counts

150 rows after merging duplicates across the docs and the code (several rows
group a few related constants): the twelve above, then 25 in UI timing, 20 in
background work, 24 in decode and GPU, 18 in judging photos, 5 in grouping, 8
in the look, 5 in HDR, 12 in import and catalog, 7 in timeouts and 6 for
builders, plus 8 stale texts. Roughly a third need JW's eyes or labels. One
labelling session (section D) would settle most of those.
