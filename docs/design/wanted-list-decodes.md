# Decoding what you're about to look at: the wanted list

**Status:** v1.7 (2026-09-12; #536: §3.2 records the one-over-the-cap place for an awaited open, 2d780d1; v1.6, #552: rawler's CRX decode is rayon-parallel per tile and plane, so the Phase 2 check goes per line in `PlaneLineIter::next`, latency microseconds not a plane), planner, for the Code Reviewer and then a
builder. JW's design, relayed by the Code Reviewer on 2026-09-06, his words
quoted. Replaces the photo-open decode limit (`OPEN_GATE` / `run_gated`) and
the decode-ahead threads. Names are JW's, §10.

## 1. In plain English

When you step through photos in Develop, Storylight decodes the one you're on
and, in the background, the ones next to it, so the next arrow press is
instant. Today that is two separate mechanisms: a two-at-a-time limit on
opens, with a check that nobody overtook you while you waited, and a
"decode-ahead" that starts a thread per neighbour the UI names. Neither knows
about the other, a decode that is no longer useful runs to the end anyway
(~0.5–0.8 s of CPU and up to 180 MB), and the cache is a fixed 320 MB
whatever the machine has.

JW's design replaces both with one idea: **a wanted list**. One function
looks at where you are (the Develop photo and its stack, or the open stack, or
the Library position) and what is already decoded, and returns the ordered
list of photos worth decoding next: the current one, then ±1, ±2, … until
the memory budget runs out. It is recomputed every time the position changes.
Two or three decoder workers take the top entry that nobody is decoding yet.
A decode whose photo falls off the list is **cancelled**, at the next stop
point — between stages, between 10 MB chunks of the file read and, once
rawler is patched, between tiles inside the decompressor.
The cache is sized from the machine's free memory, not a constant.

"I think we have a method to determine which if any images should be decoded
based on what has already been decoded and the current position (whether in
develop or otherwise.)" — JW.

## 2. What exists (`app/src-tauri/src/main.rs` unless noted)

| Piece | Lines | What it does today |
|---|---|---|
| `OPEN_GEN`, `SUPERSEDED` | 556, 601 | a generation counter; an open overtaken by a newer one reports "superseded" and the UI ignores it |
| `OPEN_DECODES_AT_ONCE = 2`, `OPEN_GATE`, `run_gated` | 578–596 | a 2-permit semaphore for interactive opens; an open that waited and was overtaken never starts (#507) |
| `open_decode` | 654–731 | step 1 (no permit): stored edit, decode-ahead copy or wait for one in flight (`decode_ahead_wait`, 10 s cap); step 2: the real decode under the permit |
| `DecodeCache`, `DECODE_CACHE_BYTES = 320 MB` | 50–88 | LRU by bytes, cleared on leaving Develop (`clear_decode_cache`, ui/main.js:369) |
| `decode_for_cache`, `decode_guarded` | 111–175 | decode with panic guard, `offer_raw_clip`, insert unless the cache was cleared meanwhile (epoch) |
| `prefetch_decode` / `start_decode_ahead` | 878–922 | one `sl-decode-ahead` thread per path at below-normal priority; the UI sends ±1 (ui/library.js:3650–3654) |
| `Viewport::decode_raw` (pipeline lib.rs:1991) | | header check → `rawler::decode_file` (mmap of the whole file, then CRX decompress) → EXIF orientation → profile (DCP read + blend) → pack; **one call, no stop points** |
| `decode_rgb_image` (pipeline lib.rs:2156) | | the non-raw path from #334, CPU half: one `image` decode, then the copy to RGBA, no GPU, so a worker can run it; `load_decoded_image` (2386) then converts and uploads it in bands (`convert_into`, 2472), on the render thread (`Target::load`, render.rs:107) for the opened photo only |
| rawler 0.8 CRX (`decompressors/crx/decoder.rs`) | | **rayon-parallel**: `CodecParams::decode` runs `tiles.par_iter()` and, inside, `planes.par_iter()` → `decode_full_plane` (decoder.rs 181–184), each plane pulling its lines from `PlaneLineIter`; an R5 CR3 is 1 tile × 4 planes, so one decode already uses the rayon pool and the Phase 0 CRX times (0.56–0.69 s) include that parallelism. (v1.6 correction, #552: v1.5 read `crx/mod.rs` only and called it single-threaded.) |
| `RawSource::new_from_shared_vec(Arc<Vec<u8>>)` (rawler 0.8 `rawsource.rs:43`) | | lets us read the file ourselves and hand rawler the bytes — the chunked read needs no patch |
| measured | §4 | `decode_raw` of an R5 CR3 0.58–0.70 s from the internal drives and 1.63 s cold from the USB card (medians); a 45 MP JPEG 0.33–0.36 s to decode on a worker, then 0.26–0.33 s to convert and upload on the render thread |

## 3. Design

### 3.1 Position and `next_to_decode`

```rust
/// Where the user is, as the UI reports it (the same message the per-photo
/// scheduler's attention uses: `attention/set`).
pub struct Position {
    pub screen: Screen,                 // Develop | Stack | Library | Home
    pub current: Option<PathKey>,       // the Develop photo / the drawer's focus
    pub sequence: Vec<PathKey>,         // the stack in Develop; the open stack's frames; the Library's visible frames
    pub index: Option<usize>,           // where `current` sits in `sequence`
}

/// What is worth decoding next, best first. Pure: no I/O, no clock.
pub fn next_to_decode(pos: &Position, decoded: &dyn Fn(&PathKey) -> Option<usize> /* bytes if cached */,
              budget_bytes: usize, bytes_of: &dyn Fn(&PathKey) -> usize) -> DecodeQueue /* Vec<PathKey>, best first */
```

Order (JW, 2026-09-06: "I'm much more likely to go forward than back so
once we get past −2, it should probably be 2 forward for every one
backward, ie −2, −1, 1, 2, 3, 4 / −3, −2, −1, 1, 2, 3, 4, 5, 6"): `current`,
then `+1, −1, +2, −2`, then two forward for one back: `+3, +4, −3, +5, +6,
−4, +7, +8, −5, …`. Check: six entries beyond current are {−2…+4}, nine
are {−3…+6}, his two examples. "Forward" is the stack's order (next = +1).
Entries already decoded are skipped; stop when the bytes of the kept
entries (cached ones count, they stay) plus the next candidate would exceed
`budget_bytes`. On `Screen::Library` with no stack open the list is empty
beyond `current` (no decode-ahead for a grid; thumbnails are the grid's
business). `Home`: empty.

`bytes_of` estimates from the catalog's stored dimensions: raw `w·h·2`
(+ look data), JPEG/PNG/TIFF `w·h·4` (or `·8` for 16-bit, from the header's
bit depth), falling back to the last decode's measured `Decoded::bytes()`
for the same camera, else 100 MB.

Recomputed on every `attention/set` (position change) and after every decode
finishes (the list shrinks); the result is diffed against what is in flight:
entries no longer wanted are **cancelled** (§3.4), new entries are queued.

### 3.2 Sizing: the cache and the workers

**Cache budget** (JW: "40% of available memory / memory per image"):
`budget_bytes = 0.40 × (available_memory + cache_bytes_now)`, i.e. 40% of
what would be free if the cache were empty. Not plain available: the
cache's own decodes count as used memory, so as it filled, available would
drop, the budget shrink, and the newest decodes be evicted with no other app
involved (review). `available_memory` is the health monitor's last sample
(`health::latest().memory`, sysinfo, every ~1.5 s); `cache_bytes_now` is
the cache's own sum. Recomputed with the list. The cache keeps decoded results
within that budget; eviction is "farthest from the current index first"
(not LRU: the list *is* the recency, so farthest means last in the list's
order, which puts the photo behind before the one ahead at the same
distance), never the current photo. On leaving
Develop the budget drops to the current photo only (today's `clear`), so
memory does not linger while browsing. Floor 1 entry; cap = the budget, not
a constant. Replaces `DECODE_CACHE_BYTES`.

**Worker count** (JW: "based on score-or-computed-availability"; processor,
not memory): `workers = clamp(round(cores/4 × processor_score/4), 1, 3)`
re-evaluated when a worker goes idle: on a 12-thread machine at an idle
processor score (4.0) that is 3, at a busy one (2.0) 2, at a saturated one 1.
Decoders run at normal thread priority (they are the user's action), one
below-normal when the list entry is beyond ±1 (the user is not waiting for
it yet). A decoder never takes an entry outside the list.

**One over the cap for an awaited open** (2d780d1, the Phase 1b follow-up
the Code Reviewer asked for before Phase 2): a cancelled job keeps counting
in `running` until its decode ends, and a decode on the mapped read cannot
stop before its decompress is over (about 0.6 s from an SSD, 1.5 s from the
card), so fast clicking could leave the newest open waiting behind up to
three stale decodes. Now a job an open is waiting for may start while
`running` is at the cap, one over at most: the pool has `MOST_WORKERS + 1`
threads, `Shared::work` takes any job below the cap and only a waited-for
job at exactly the cap (`State::take(only_waited)`), nothing above it. Only
the newest open holds a waiter (`release_waiters` drains the older ones on
each open), so never more than one extra decode runs. What remains, and is
listed in docs/old/decisions-2026-10.md for JW: stale decodes still hold their
workers to the end of their decompress, so neighbour decodes queue behind
them (#548; the Phase 2 per-line check makes them let go within a line).
Note (#552): a CRX decode is itself rayon-parallel across its planes
(§3 table), so up to three workers compete with each other inside the
rayon pool; the worker count is a count of decodes in flight, not of busy
cores. Bear this in mind when weighing #548 ("stale mapped decodes hold
their workers"): with the Phase 2 patch a stale decode lets go within a
line.

**The current photo is decoded with at most the next one beside it** (#575,
2026-09-13). A neighbour's decode beside the one the user waits for slows it:
on the SSD a cold decode took 467 ms alone and 761 ms with two neighbours
started in the same millisecond (examples/decode_contention.rs, with mimalloc;
745 and 3826 ms on the Windows heap, which parallel decodes contend in). So
while the current photo has a decode, queued or running, `State::take` hands
out only its job and the next photo's (`NEXT_BESIDE_THE_CURRENT`, the photo
after it in the stack), and when that decode has not started yet, the other
neighbours already running are stopped and queued again (`State::recompute`);
they start once the current photo is made or has failed. When the user steps
onto a neighbour that is already running nothing is stopped (stopping the rest
made each further arrow wait for them again, 250 to 440 ms an arrow against
0), and no new neighbour starts until it is made. Measured through the real
pool and decoder on JW's SSD (`decodes::session_memory`, an ignored test,
5 runs each): alone, the first open took 604 to 618 ms, the first arrow
(300 ms later) waited 503 to 574 ms and the second 0; with the next photo
beside the opened one, the open took 743 to 798 ms, the first arrow 0 and the
second 182 to 299 ms; at 1 s between arrows every arrow, the second and third
included, took 0 to 1 ms. The second was chosen: the first arrow is the step
most often taken after an open (Planner). The photo beside the opened one is
always the next after it in the stack: a version that followed the direction of
the last move (the one before, going back) showed no difference on a walk
back through a stack and was dropped. Before this change the open took 719 to
1894 ms with all the neighbours beside it.

### 3.3 Opening a photo

`open_image` becomes: set the position (current = this photo, the stack as
the sequence) → the list is recomputed → **await the current photo's result**
from the scheduler (a oneshot per path; a cache hit resolves at once) → the
render thread's `Msg::Load` as today. The current photo is always entry 0, so
it is decoded first, by the next free worker, alone (see above: the
neighbours running are stopped and wait for it), and whatever fell off the
list is cancelled. This keeps today's one awaited thing
in Develop (the picture you clicked) and removes `OPEN_GATE`, `run_gated`,
`decode_ahead_wait`, `prefetch_decode`, `start_decode_ahead` and the
`inflight` set. `OPEN_GEN`/`SUPERSEDED` stay: an open overtaken before its
result arrives still reports superseded (the ui-smoke and render tests for
A-B-A and a held arrow key, #505/#507, keep passing — the behaviour is the
same, the mechanism is the list).

A profile switch (`profile: Some(..)`) is a decode the cache never held
(today's rule); it goes through the same worker with `cache: false`.

### 3.4 Cancellation

Each queued decode gets a `CancelFlag` (an `Arc<AtomicBool>`); recomputing
the list sets it for every in-flight entry that is no longer wanted (JW: "if
it's still in the list of not-yet-decoded. This would also handle
check-for-moved on" — a photo that moved or was removed is not in the
sequence, so it is cancelled the same way). The decode checks the flag at
**stop points**, cheapest first:

| Stop point | Where | Granularity |
|---|---|---|
| file read | our own read loop into a `Vec<u8>`, **10 MB chunks** (JW: "Can we do like 10mb at a time?"), then `RawSource::new_from_shared_vec`; for a CR3, only the bytes the decode touches (§4). The entry that is `current` when its worker starts it reads through rawler's mapped read instead, which has no read stop point: rawler reads the pages inside the one decode call (§4, Q5) | per chunk for every other entry; matters most on USB/HDD where the read is the long stage |
| between stages | `decode_raw`: before the read and between its chunks (a chunked read only: the mapped read happens inside the decompress call), after header/metadata (so before the decompress), after the decompress (before the profile; the mapped read has this one only); non-raw: before the decode (the read and the one `image` decode are all a worker runs) | per stage |
| inside the decompressor | rawler CRX: per line, in `PlaneLineIter::next` (§3.5) | per line: a relaxed atomic load each, a few thousand lines per plane, so cancel latency is microseconds; an `Err` from any plane short-circuits the rayon `collect`, so the sibling planes stop at their next line |
| none: the render thread's loads | `load_decoded*`: the raw plane upload (one call, ~60 ms) and the non-raw convert + banded upload (`convert_into`, #334) | not stop points of a wanted-list entry: only the render thread runs them, for the opened photo (§4). A band check there could only abandon an open overtaken mid-load (the `OPEN_GEN` mechanism) |

A cancelled decode returns `Err(Cancelled)`; the worker drops it, publishes
nothing, and takes the next entry. The current photo's decode is never
cancelled *by the list* (it is always wanted); it can be replaced by an open
of the same photo with a colour profile (the profiled decode cancels the
default one and takes its place: `decodes.rs`, `State::recompute`), and a
decode an open is waiting for is never dropped. Once the user moves on its open is
superseded (§3.3) and it is an ordinary entry that falls off the list like
any other, but the worker chose its read when it started it: a decode that
started on the mapped read has no read stop point and the first stage check
after it comes when the decompress is over, so in Phase 1 it runs to the end,
and from Phase 2 the per-line check stops it (§4, Q5).

### 3.5 The rawler patch

The decompressor has no stop point, and it is the big stage (most of the
0.58–0.70 s of `decode_raw`; the decompress alone is 0.56–0.69 s on the
internal drives, §4). JW: patch rawler, "We'll submit it as a PR but for now
keep our branch."

- **After HDR WP1 lands** (rawler 0.8; Todos 2 is on it). Fork
  `storytold`-style: a public repo `rawler` under JW's GitHub, branch
  `cancel`, from the 0.8.0 tag. Workspace `Cargo.toml`:
  `[patch.crates-io] rawler = { git = "https://github.com/<jw>/rawler", branch = "cancel" }`.
  LGPL-2.1 as today; the fork is public, which the licence asks for.
- **The change** (small, upstreamable): a `cancel: Option<Arc<AtomicBool>>`
  on `RawDecodeParams` (it already carries per-decode options and is
  threaded to every decoder), a `RawlerError::Cancelled` variant, and a
  check in the CRX path **per line, in `PlaneLineIter::next`** (one relaxed
  atomic load per line; the LJPEG/other paths later, same shape). Details
  found by Todos 2 reading the 0.8.0 source (#552): `RawDecodeParams`
  derives `Hash`/`Eq` (it keys the decoder's cache) and
  `Option<Arc<AtomicBool>>` is not `Hash`, so the field needs a manual
  `Hash`/`Eq` that ignores it, or a wrapper type; `CodecParams` is `Copy`,
  so the flag travels beside it, not inside; keep `decompress_crx_image(buf,
  cmp1)` as a wrapper over a new `decompress_crx_image_cancellable(buf, cmp1,
  Option<&AtomicBool>)` so the PR changes no public signature; `cr3.rs` 316
  stringifies the error (`format!("Failed to decode raw: {}", e)`), so
  `Cancelled` must be matched before that line.
  `decode_file` keeps its signature; we call `get_decoder` +
  `raw_image(&source, &params, false)` ourselves, which we do anyway for the
  chunked read.
- **Upstream PR** as the last step, with the fork pinned to a commit until
  it merges; then back to crates.io.
- **Not now**: decoding in a separate process (kill = cancel for free, and a
  rawler panic cannot take the app down). Costs a pipe for ~100 MB per
  decode and a second binary; worth revisiting only if the patch is refused
  upstream and the fork becomes a burden.

### 3.6 Fit with per-photo-scheduling.md

Decodes stay a **separate scheduler**, fed by the same signal:

- The per-photo scheduler's jobs are *chores* (measure, fingerprint) on the
  lowest-priority pool, keyed by lanes, with results to the catalog. Decodes
  are the user's *action*: the thing on screen, at normal priority, held in
  memory, awaited by `open_image`. Putting them in the chore pool would make
  the picture you clicked wait behind sharpness passes — the inversion the
  priority order forbids.
- Both read **`attention/set`** (the per-photo plan §3.1): one message from
  the UI drives the chores' lanes and the wanted list. The UI's
  `prefetch_decode` call goes away; the position message replaces it.
- The per-photo scheduler's Action lane (an agent's `rank_stack` needing a
  frame) does not use the wanted list: it needs measurements, not a Bayer
  plane in memory.

So: one attention signal, two consumers, no shared queue. If later the two
want one worker pool, the wanted list is just another job source with lane
`Open`; nothing here prevents that.

### 3.7 What retires, and #532

`OPEN_GATE`, `run_gated`, `OPEN_DECODES_AT_ONCE`, `decode_ahead_wait`,
`prefetch_decode`, `start_decode_ahead`, `DecodeCache::inflight`,
`DECODE_CACHE_BYTES`, `clear_decode_cache` (becomes "position left Develop").
The pending rename of `OPEN_GATE`/`run_gated` in **#532 is moot**: they are
deleted, not renamed. `OPEN_GEN`/`SUPERSEDED` stay and are not gate-named.

## 4. Measure first (JW: rank the stop points)

Measured 2026-09-06 (Phase 0) with the pipeline example
`crates/pipeline/examples/decode_stages.rs`, which takes one real R5 CR3
through the stages `decode_raw` and `load_decoded` go through and times each
on its own: read (the whole file; in 10 MiB chunks into a `Vec` for
`RawSource::new_from_shared_vec`; and, as a control, only the bytes the decode
touches), header + metadata (`get_decoder`, `raw_metadata`), CRX decompress
(`raw_image`), EXIF orientation (open and map the file again, `get_decoder`,
`raw_metadata`: what `decode_raw` does), profile (`dcp::read` +
`from_dcp_for_light`), demosaic + upload (`load_decoded` on a real DX12
viewport, an RTX 2060), and for comparison the 45 MP JPEG path
(`decode_rgb_image` + `load_decoded_image`, real 8192x5464 R5 JPEGs). **E** is `Viewport::decode_raw(path)` as the app calls it today
(rawler maps the file and reads it as it decodes); **S** is stages 2–6 added
up (chunked read, then decode). Dev profile, as the app runs. The machine was
JW's, in use (i5-11600KF, 12 threads, 32 GB), other sessions compiling at
times; the numbers are the set started in a quiet window (no cargo or rustc
running, CPU under 25%; a build started during the NVMe set, probably in its
run 3, whose decompress took 755 ms cold and 786 warm; the SATA and USB sets
ended quiet), five runs per condition, median with min–max in parentheses.

**Sources.** NVMe: C: (CT4000P3PSSD8), five copies of R5 CR3s written with
`robocopy /J` and read with `FILE_FLAG_NO_BUFFERING` for the read stages (so
those are truly cold); whether E, which maps the file, found them cold could
not be shown. SATA: E: (CT2000MX500), JW's library read in place. USB: D: (WDC
SanDisk CFexpress card in the USB reader, exFAT), read in place. In place,
cold means three files this process had never read per run (whole-file read;
chunked read and stages 3–7; E), within 0.4 MB of each other in size; the
check is that the cold buffered read runs at the same speed as an unbuffered
read of a file (stage 0): SATA 441 against 466 MB/s, USB 36.7 against 40.4.
Warm is the same files read again at once. File sizes (MB): NVMe 38.8–56.0,
SATA 31.7–54.5, USB 42.8–53.8; every raw 8352x5586.

| ms (MB/s for rates) | NVMe cold | NVMe warm | SATA cold | SATA warm | USB cold | USB warm |
|---|---|---|---|---|---|---|
| 0 read whole file, cache bypassed | – | – | 105 (69–170) | – | 1256 (1183–1332) | – |
| 1 read whole file | 33 (26–52) | 19 (14–24) | 114 (75–121) | 17.5 (12–20) | 1338 (1185–1432) | 16 (14–18) |
| 1 …in MB/s | 1503 (1078–1687) | 2638 (2257–3100) | 441 (393–449) | 2553 (2250–3208) | 36.7 (35.3–40.2) | 3073 (2898–3313) |
| 2 read in 10 MiB chunks | 20 (15–103) | 14 (13–24) | 98 (68–163) | 16 (13–21) | 1278 (1201–1368) | 15 (13–18) |
| 2 …in MB/s | 2659 (544–2683) | 3106 (2342–3779) | 505 (276–507) | 2611 (2123–3364) | 39.3 (35.7–39.7) | 3441 (2728–3505) |
| 3 header + metadata | 0.26 (0.22–1.08) | 0.25 (0.22–0.28) | 0.31 (0.27–0.64) | 0.38 (0.27–0.47) | 0.32 (0.24–0.59) | 0.24 (0.22–0.73) |
| 4 CRX decompress | 621 (544–755) | 556 (514–786) | 597 (528–2698) | 691 (534–830) | 545 (526–583) | 538 (522–565) |
| 5 EXIF orientation | 0.51 (0.45–0.79) | 0.49 (0.45–0.89) | 0.56 (0.51–1.27) | 0.73 (0.45–1.17) | 0.68 (0.42–0.87) | 0.42 (0.38–0.80) |
| 6 profile (DCP read + blend) | 0.10 (0.10–0.30) | 0.10 (0.10–0.16) | 0.12 (0.10–0.17) | 0.11 (0.10–0.15) | 0.15 (0.10–0.17) | 0.11 (0.10–0.16) |
| 7 demosaic + upload (GPU) | 131 (119–149) | 150 (147–156) | 173 (124–749) | 165 (96–299) | 317 (297–343) | 108 (95–127) |
| S stages 2–6 in a row | 639 (565–858) | 581 (530–805) | 677 (636–2863) | 706 (551–853) | 1813 (1747–1927) | 551 (538–581) |
| E `decode_raw`, as today | 634 (585–804) | 579 (506–704) | 702 (637–2677) | 624 (560–756) | 1626 (1445–1764) | 536 (505–577) |
| 8 JPEG read | 7.8 (7.4–8.3) | 5.3 (4.4–5.8) | 39 (38–56) | 5.5 (4.0–9.8) | – | – |
| 8 JPEG decode (`decode_rgb_image`) | 326 (313–344) | 345 (334–430) | 341 (333–462) | 360 (311–456) | – | – |
| 8 JPEG convert + upload | 330 (245–425) | 267 (260–316) | 260 (253–495) | 296 (248–548) | – | – |

Share of stages 2–7, from the medians:

| | NVMe cold | NVMe warm | SATA cold | SATA warm | USB cold | USB warm |
|---|---|---|---|---|---|---|
| 2 read, chunked | 3% | 2% | 11% | 2% | 60% | 2% |
| 3, 5, 6 header, orientation, profile | 0% | 0% | 0% | 0% | 0% | 0% |
| 4 CRX decompress | 80% | 77% | 69% | 79% | 25% | 81% |
| 7 demosaic + upload | 17% | 21% | 20% | 19% | 15% | 16% |
| sum of the medians (ms) | 773 | 721 | 869 | 873 | 2140 | 661 |
| decompress, of the CPU half (2–6) | 97% | 97% | 86% | 97% | 30% | 97% |

Notes. `raw_image` called without the decompress (its `dummy` flag) takes 0.1
ms, so stage 4 is the decompressor and nothing else. The JPEG rows are five
R5 JPEGs (12.8–22.0 MB on SATA; two files of 14.9 and 16.4 MB, cycled, on
NVMe); the card holds only two, read in an earlier set (8.4 MB in 243 and 252
ms, 34 MB/s). Right after the 1.6 s wait for the card the GPU passes ran
about 4x slower (demosaic 152 ms, mip chain 113, against 33 and 26 on NVMe);
the GPU clocking down while idle is the likely cause, not measured. Two
earlier sets of five (other files, some with builds running, CPU 8–100%)
show the same stage shares, but with sessions compiling the decompress ran
0.6–1.2 s (medians 667 ms NVMe, 1071 ms USB) and single runs reached 2.3–2.7 s
(the 2698 ms SATA run above), so a held arrow key on a busy machine is worse
than the table.

**Ranking.** On NVMe and SATA the CRX decompress is the stop point that
matters: 0.56–0.69 s, 69–80% of stages 2–7 and 86–97% of the CPU half. All
that comes before it takes 0.02 s (NVMe) to 0.1 s (SATA) and all that comes
after it under 1 ms, so a check between stages only catches a decode in its
first 0.1 s; only the rawler patch (Phase 2) stops a skipped photo costing
0.6 s of a core, and it should follow Phase 1 at once. On the card the read
is the long stage, 1.28 s at 39 MB/s, 60% of the total and 70% of the CPU
half, so there the chunked read is the stop point that matters (a cancel
within 10 MiB is 0.27 s); on SATA the read is 98 ms (11%) and on NVMe 20 ms
(3%), where chunking buys little, and 39 MB/s is USB 2 speed, so the port or
cable is worth checking. Stage 7 (0.13–0.17 s) is the render thread's, for
the opened photo only and never a wanted-list entry, so it needs no stop
point.

**The mapped decode against the chunked read.** On the card today's mapped
`decode_raw` (E) takes 1.63 s against 1.81 s for the whole-file chunked read
plus decode (S): E faster in all five runs, by 0.12–0.39 s (paired median
0.16 s), and S 11% slower than today against §8's "the first open of a photo
is not slower than today". Two things differ. S reads the whole file and E
reads only what the decode touches: the mapped pages fault in lazily (rawler
asks memmap2 to populate, which it ignores on Windows) and rawler's CR3
`raw_image` takes the raw track's bytes alone, so the embedded JPEG previews
stay unread; on 19 R5 CR3s the raw track is 81–92% of the file and the
previews are 2.6–9.6 MB, 0.07–0.25 s at 39 MB/s, and the five ranged files
of the second USB set below left 5.8–10.3 MB unread, 0.15–0.26 s at 39 MB/s.
And E can overlap the card's read with the decompressor, which a read followed
by a decode cannot. Stage 2t of `decode_stages` separates the two: it reads in
10 MiB reads only the bytes the decode touches (the head of the file, the raw
track's sample and the CTMD sample, located as rawler locates them; the head,
0.2–0.9 MB, is mostly two uuid boxes the decode only skips over), then decodes
them (T), the pixels checked against a decode of the whole file. A CR3's white
balance, black and white levels, active and crop area, orientation and exif do
not come from the raw track but from the CTMD sample and the head, so equal
pixels do not show that those bytes were enough; the example also stops on any
difference in them (`metadata_differences`), outside 2t's timing, and one
pass of two runs on eight files from the card (ranged files of 43.7 and 47.0
MB, 40.8 and 40.2 MB of them read; cold and warm) found none. Dropping the CTMD
range on purpose made rawler 0.8 panic in `Ctmd::new` (`attempt to subtract
with overflow`, cr3.rs:658, a dev build) instead of falling back to a default
white balance: a missing CTMD sample is loud, so the ranged decode belongs
inside the poison-file guards, and the metadata check is for a CTMD that parses
but holds other bytes. A second USB set of five, on 20
other files from the card (four per run, none read by an earlier set;
42.5–52.7 MB, the read covering 80–87% of each file), started and ended quiet
(CPU 19% and 24%, no builds); the cold buffered read ran at the device's
speed, 36.0–40.2 MB/s against 36.3–40.4 unbuffered:

| USB cold, ms | median (min–max) |
|---|---|
| 2 whole file, 10 MiB reads | 1257 (1124–1331) |
| 2t only the bytes the decode touches | 1038 (997–1158) |
| 4 CRX decompress | 567 (535–612) |
| E `decode_raw`, as today | 1414 (1256–1533) |
| S whole-file read, then decode | 1837 (1671–1945) |
| T ranged read, then decode | 1606 (1543–1772) |

T is faster than S in all five runs, by 0.13–0.27 s (paired median 0.17 s,
the previews' share of the gap), and slower than E in all five, by 0.07–0.32
s (paired median 0.29 s, 5–24%). E, 1.41 s, is less than the ranged read plus
the decompress, 1.04 + 0.57 = 1.61 s, which fits the OS reading ahead while
the decompressor runs; that overlap is not measured on its own. (E ran 1.41 s
here against 1.63 s in the table's set, on other files; S ran 1.84 s against
1.81 s.) So reading only the raw track's range does not meet §8 on the card
by itself: Phase 1 should use the ranged chunked read for the background
entries (it stops within 10 MiB, and takes 0.17 s less than the whole file)
and keep the mapped `decode_raw` for the photo being opened. That one has no
read stop point: rawler reads the mapped file inside the one decode call, and
the worker fixes the path when it starts the entry. §3.3 makes `current` entry
0 of every recompute and a worker starts it at once, so on a held arrow key
every photo passes through `current` and starts a mapped decode. Once the user
moves on, that photo is an ordinary entry and can fall off the list (a far
jump, the 8-entry budget of a 2 GB machine, a long hold), but in Phase 1 its
decode runs to the end: on the card a skipped photo costs its full 1.4–1.6 s
(E above), reads its 36–42 MB from the card's 39 MB/s and holds one of at most
three workers (§3.2) meanwhile, which is reasoned and not measured. The
Phase 2 per-line check should stop it, since the mapped pages fault in during
the decompress (not measured). One ranged path for everything would cost 0.29 s
on the first open from a USB card and cancel every skipped photo within
10 MiB: it trades §8's first-open criterion for its skipped-photo one (Q5,
§9). That choice rests on E being faster than T, not on why. A
ranged read needs the container's sample table, so it is a CR3 path; other
raw formats would read the whole file in chunks.

In the second earlier USB set, the one disturbed by builds, E was not faster
than S (slower in 4 of 5 runs; medians E 2638 ms, S 2415 ms), so E faster
than S is shown by the table's set, the first earlier set (whose stage medians
add up to 1.87 s against E's 1.67 s) and this one.

**The JPEG path.** The 45 MP JPEG takes 0.64–0.66 s cold on the internal
drives, about a raw's cost, but only its decode is a worker's job. A
wanted-list entry runs `decode_rgb_image` alone: the read (8 ms NVMe, 39 ms
SATA) and the 0.33–0.36 s decode inside one `image` call, then the resize and
the copy to RGBA, with no band loop and no stop point except a check before
the decode: 0.33–0.38 s that nothing cancels on NVMe and SATA, and the
rawler patch does not reach it. The convert + upload (8c, 0.26–0.33 s) is
`load_decoded_image` → `convert_into`, on the render thread for the opened
photo only, like stage 7: it takes the GPU viewport, which a worker does not
have. A band check there could only abandon an open overtaken mid-load (the
`OPEN_GEN` mechanism), not cancel a wanted-list entry, so Phase 1 ships the
chunked read and the stage checks (free), and no band checks.


### Cancel latency (Phase 2's column, measured 2026-09-26)

`decode_stages --cancel-latency <CR3>` (same example, a mode of its own): one real R5 CR3 on the SATA library drive
(`_T1A1070.CR3`, read only, warm), `Viewport::decode_raw` mapped, the `CancelFlag` set from another thread at a fraction
of the whole decode (673 ms here, the quickest of three), five times per point; the time from the flag to the return
with `Cancelled`. Dev profile, other sessions' builds possibly running.

| flag set at | 10% (67 ms) | 25% (168 ms) | 50% (336 ms) | 75% (505 ms) | 90% (605 ms) |
|---|---|---|---|---|---|
| stop latency, ms: median (min-max) | 6.1 (5.2-10.1) | 16.8 (14.0-23.2) | **232 (214-326)** | **124 (75-183)** | 25 (4-40) |
| cancelled / finished first | 5 / 0 | 5 / 0 | 5 / 0 | 5 / 0 | 5 / 0 |

Reading it. The per-line check works where a line is being produced (10%, 25%: 6 and 17 ms, in line with test 10's
7-9 ms at 60 ms in). It does not hold across the whole decompress: set around the middle, the decode ran 120-330 ms
more before it saw the flag, and the decode ended at about 570-630 ms in every case, so there is a stretch of the
decompress (stage 4 is about 80% of the decode) with no check inside it: something between the per-line output of one
plane and the next (the wavelet or the entropy decode of a plane, in rawler's `crx`) runs for 100-300 ms unchecked. So
the stop point "a line" is true early in a decode and false in the middle. A check inside that stretch (per band or per
tile row, in the fork) is the next stop point worth shipping; it is a change in the rawler fork, not a push.

## 5. Files

| File | Change |
|---|---|
| `app/src-tauri/src/decodes.rs` (new) | `Position`, `next_to_decode()` → `DecodeQueue`, `DecodeStore` (byte budget, farthest-first eviction), `DecodePool` (count from health), the per-path result channel, `attention/set` subscriber |
| `crates/pipeline/src/cancel.rs` (new) | `CancelFlag`, `Cancelled`: `decode_raw` takes them, so they live in its crate |
| `crates/pipeline/src/rawread.rs` (new) | the chunked and ranged reads (`read_whole`, `read_needed`, `read_for_decode`, `decode_chunked`, `decode_source`, moved out of `decode_stages`) and the guard that turns a rawler panic into an error |
| `app/src-tauri/src/main.rs` | `open_image`/`open_decode` use the scheduler; delete the retired items (§3.7); `decode_guarded` takes a `&CancelFlag` |
| `crates/pipeline/src/lib.rs` | `decode_raw(path, profile, cancel, mapped)`: the worker sets `mapped` when it starts the entry, true for `Position::current` (rawler's own mapped read, no read stop point, §4), false for every other entry (a chunked read, for a CR3 the ranged one, §4 → `RawSource::new_from_shared_vec`); if every entry moves to the ranged read (Q5, switch-over condition), `mapped` goes; stage checks, `Err(Cancelled)`; `decode_rgb_image` the same, with one check before the decode; the convert/upload loops (the render thread's) get none |
| `crates/pipeline/examples/decode_stages.rs` | §4 |
| `ui/library.js`, `ui/main.js` | `prefetch_decode` call removed; `attention/set` carries the Develop position (stack + index) — the same message per-photo-scheduling.md adds; `clear_decode_cache` → part of the position change |
| `Cargo.toml` (workspace) | Phase 2: `[patch.crates-io] rawler = { git = …, branch = "cancel" }` |
| fork `rawler` branch `cancel` | Phase 2: `RawDecodeParams.cancel`, `RawlerError::Cancelled`, the CRX per-line check in `PlaneLineIter::next`; Phase 3: the PR |
| `docs/async.md`, `docs/app.md` | the decode-ahead paragraphs rewritten around the list |

## 6. Tests (fail first)

1. `next_to_decode_orders_current_then_two_forward_for_one_back_and_stops_at_the_budget`
   (pure: a sequence of 20, index 8: the first 10 are [8, 9, 7, 10, 6, 11,
   12, 5, 13, 14] — i.e. after 6 beyond current the set is {−2…+4}, after 9
   it is {−3…+6}; a budget for 3 → [8, 9, 7]; at an edge of the sequence
   the missing side is skipped, not padded).
2. `next_to_decode_skips_what_is_already_decoded_and_counts_it_against_the_budget`.
3. `next_to_decode_is_empty_beyond_current_in_the_library_grid_and_empty_on_home`.
4. `recomputing_the_queue_cancels_in_flight_decodes_that_fell_off_it` (fake
   decoder that blocks on a latch and reports its flag; step from 4 to 8:
   the decode of 2 is cancelled, 4 and 5 are kept if still within budget).
5. `the_store_evicts_farthest_from_current_first_and_never_the_current`.
6. `budget_follows_available_memory_and_filling_the_cache_does_not_shrink_it`
   (inject a health sample; 40% of 4 GB with 93 MB entries → 17 entries,
   then another app takes 3 GB → 4; and with the cache holding 1.5 GB and
   available reported 1.5 GB lower, the budget is unchanged).
7. `decode_pool_size_follows_cores_and_processor_score` (12 threads: 3 at 4.0,
   2 at 2.0, 1 at 0.5; 4 threads: never above 1… table in the test).
8. `open_image_awaits_only_the_current_photo_and_an_overtaken_open_says_superseded`
   (the existing #505/#507 tests re-pointed at the scheduler; A-B-A and the
   held arrow key).
9. The stop points (pipeline), four tests:
   - `a_read_stops_within_a_chunk_of_the_flag_being_set` (`rawread`: a fake
     50 MB file read through the chunked reader with the flag set after
     chunk 2 reads ≤ 30 MB; the same for the ranges of a CR3; a flag set
     before the first read reads nothing).
   - `a_decode_stops_before_the_profile_when_the_flag_is_set` (a flag set
     between stages returns `Cancelled` before the profile stage).
   - `a_decode_of_an_image_stops_before_the_decode_when_the_flag_is_set` (a
     flag set before the decode of a non-raw returns `Cancelled` without
     decoding).
   - `a_real_cr3_decode_stops_at_each_stop_point` (a mapped decode with the
     flag set is cancelled once the decompress is over, a chunked one reads
     nothing, and on bytes already read the decode stops before the
     decompress; SKIP without a CR3 in the corpus).
10. Phase 2: `a_crx_decode_cancelled_early_returns_within_a_line`: a flag set early in the decompress
    (60 ms in, or a third of the way in) stops it within a decoded line (timed against the five-run baseline;
    SKIP without a CR3 in the corpus). Renamed 2026-09-26 at the Code Reviewer's request (was
    `…_mid_way_returns_within_one_plane`): Phase 0 measured an unchecked 100-300 ms stretch in the middle of
    the crx decompress, so only an early flag returns within a line. A check inside that stretch is the fork
    fix parked with #545.
11. `a_moved_photo_leaves_the_list_and_its_decode_is_cancelled`.
12. ui-smoke: `the UI sends attention/set with the Develop position and never
    calls prefetch_decode`.
13. The two reads (§4), seven tests:
    - `a_ranged_decode_of_a_cr3_equals_the_mapped_decode` (pipeline: one CR3
      decoded from the ranged bytes and by rawler's mapped read; the pixels,
      the white balance as bits (a NaN channel is not `==` itself), the black
      and white levels, active and crop area, orientation and exif all equal,
      so a wrong CTMD range cannot pass on its pixels;
      `rawread::metadata_differences` is the model; the orientation is
      also checked on a copy whose EXIF says it is rotated; SKIP without a CR3
      in the corpus).
    - `a_bad_cr3_is_an_error_from_the_ranged_read_and_not_a_panic` (synthetic
      heads, so it runs on a fresh clone: a 0-byte file and a file cut inside
      a box header, which `decode_raw`'s 16-byte header check refuses before
      the ranged read starts, so `rawread`'s own tests put those two to
      `mdat_data_start` and `read_needed`; no `moov` (with and without an
      `mdat`), a `moov` of junk or with only a header box, an `mdat` header
      and nothing else, a box larger than the file, 64-bit box sizes that wrap;
      and the heads that panic rawler 0.8 in `Bmff::new`, which the ranged
      read runs first on the head: an ftyp box of 8 or 12 bytes (and the
      shorter ones of 0 and 4, which the walk over the box headers refuses
      first) and an mvhd box of version 2 or more. `FtypBox::read_box`
      subtracts 16 from the box size (a panic in a build with overflow
      checks, as the dev and test profiles are) and `MvhdBox::read_box`
      asserts the version. Each case returns `Err` from `decode_raw` and
      none panics out of it, all inside the poison-file guards; a range past
      the end of the buffer is `read_ranges`' own error, held in `rawread`'s
      tests).
    - `a_spoiled_real_cr3_is_an_error_from_decode_raw_and_not_a_panic` (a real
      CR3, spoiled in copies in the temp folder: cut inside the head, inside
      the raw track's sample, inside the CTMD sample, and cut just after the
      head, so that the sample table points past the end of the file; and
      with the CTMD sample zeroed, which panics rawler 0.8 (§4); each
      returns `Err` from `decode_raw`, none panics; SKIP without a CR3 in the
      corpus).
    - `a_bad_tiff_based_raw_is_an_error_from_the_whole_file_read_and_not_a_panic`
      (a TIFF-based raw, either byte order, that is only a header, and a
      Canon CR2 whose maker note holds a camera-settings array of one value,
      which panics rawler 0.8 in `get_lens_description` (`settings[22]`): the
      file is read whole and handed to rawler inside `decode_source`'s guard;
      each returns `Err` from `decode_raw`, none panics).
    - `a_raw_that_is_not_a_cr3_takes_the_whole_file_chunked_read` (a DNG or
      other non-CR3 raw and a `.CR3` that is not a BMFF container: a spy
      reader sees the whole file in reads of at most 10 MB, never a range).
    - `a_decode_of_a_non_cr3_raw_read_whole_equals_the_mapped_decode` (pipeline:
      a CR2 or DNG is read whole, every byte once, in reads of at most 10 MB,
      and `decode_raw` on that read gives what rawler's mapped read gives:
      the pixels, size, orientation, levels, crop, demosaic uniform, camera
      and profile, also on a copy whose EXIF says it is rotated; SKIP without
      a CR2 or DNG in the corpus).
    - `a_worker_starts_current_on_the_mapped_read_and_every_other_entry_on_the_chunked_one`
      (decodes.rs, fake decoder that records the `mapped` it is given: true
      for `Position::current`, false for the rest, and a photo that was
      `current` when started keeps `true` after the user moves on).

## 7. Phases

**0. Measure (done).** §4.

**1. The list, the cache, the workers, stage-level cancel (3 days).**
`decodes.rs`, `open_image` on it, the retirements, the chunked read (§4:
ranged for a CR3, every entry but `current`, unless Q5 says every entry) and
stage stop points in pipeline, the UI's position message. No rawler change.
Tests 1–9, 11–13. Run the app: arrow through a stack forwards and backwards,
hold the key, A-B-A, a profile switch mid-open, leave and re-enter Develop;
watch memory in Task Manager stay under the budget.

**2. The rawler cancel patch (1 day, after HDR WP1).** Fork, branch, patch
dependency, CRX checks, test 10. Re-run §4: the cancel latency column, on the
card too and for a decode on the mapped read (Q5).

**3. Upstream (½ day).** The PR, with the fork pinned until it merges.

## 8. Acceptance

- Stepping forward through a 12-frame stack of R5 CR3s with the list warm:
  every arrow press paints in ≤ 100 ms (today's decode-ahead hit, 30–60 ms,
  plus the upload).
- Holding →: the decodes of photos skipped over are cancelled within one
  stage (Phase 1) or one plane (Phase 2); the log shows `cancelled` lines and
  CPU in Task Manager does not stack up as it does today. A decode that started
  on the mapped read (§4, Q5) has no read stop point: in Phase 1 it finishes
  its decompress, on the card 1.4–1.6 s.
- Memory: with 8 GB available the cache holds ~34 raw decodes' worth of
  budget and never exceeds 40% of available; with 2 GB available, 8; the
  numbers are logged at each recompute.
- USB drive: the first open of a photo is not slower than today (the opened
  photo keeps the mapped decode, §4), and a skipped background entry stops
  reading within 10 MB. A photo that was `current` when its worker started it
  is not a background entry: it reads to the end in Phase 1 (Q5).

## 9. For JW (recommendations in brackets)

- **Q1. Direction bias.** Decided (JW, 2026-09-06): ±1, ±2, then two
  forward for one back (§3.1). Fixed, not learned from how he has been
  stepping.
- **Q2.** Decided (JW, 2026-09-06: "yes"): when another app takes memory
  the cache shrinks on the next recompute only, never on a timer, so it
  shrinks when you move, not while you look. [evict on recompute
  only, never on a timer, so the cache shrinks when you move, not while you
  look]
- **Q3.** Decided (JW: "fine"): ±1 at normal priority, beyond that
  below-normal.
- **Q4.** Decided (JW: "yes"): the rawler fork lives under JW's GitHub
  account, public (LGPL-2.1), branch `cancel`.
- **Q5. Which read for the photo being opened?** Decided (Code Reviewer,
  2026-09-06, a technical call): (a), the mapped read for `current` only and
  the ranged read for every other entry; switch everything to ranged if Phase 2
  slips or a held key on the card proves bad. §8's two USB
  criteria pull apart; the numbers are §4's. (a) Rawler's mapped read
  for the entry that is `current` when its worker starts it, a chunked or
  ranged read for the rest (§4 as written): the first open from a card is as
  fast as today, but the mapped decode has no read stop point, so a photo that
  was `current` and then skipped (every photo on a held arrow key) runs its
  full 1.4–1.6 s from the card in Phase 1. (b) The ranged read for every
  entry: every skipped photo stops reading within 10 MiB, but the first open
  from a card is 0.29 s slower (paired median, 5–24%), which gives up "the
  first open of a photo is not slower than today". On NVMe and SATA the read
  is 3–11% of a decode and the two choices do not differ; the decompress runs
  to the end under both until Phase 2. [(a): Phase 2 follows Phase 1 at once
  (§7) and its per-line check should stop a mapped decode too, which Phase 2
  measures on the card; (b) would give up a criterion for a gap of one phase.
  Take (b) if Phase 2 slips, or if a held arrow key on the card proves bad
  under (a): the unmeasured risk is that abandoned mapped decodes hold all
  three workers and share the card's 39 MB/s with the photo finally opened.]

## 10. Names (JW, 2026-09-06: "fine" to the recommendations; final)

| Thing | Name |
|---|---|
| the function | `next_to_decode` |
| its output | `DecodeQueue` |
| the position struct | `Position` |
| the cache | `DecodeStore` (`Decoded` stays the single-decode type from #334) |
| the workers | `DecodePool` |
| the flag | `CancelFlag` |
| the error | `Cancelled` |
| the module | `app/src-tauri/src/decodes.rs` |

Builders use these and nothing else.
