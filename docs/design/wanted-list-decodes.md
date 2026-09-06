# Decoding what you're about to look at: the wanted list

**Status:** v1.2 (2026-09-06; v1.1 plus JW's forward bias in the order), planner, for the Code Reviewer and then a
builder. JW's design, relayed by the Code Reviewer on 2026-09-06, his words
quoted. Replaces the photo-open decode limit (`OPEN_GATE` / `run_gated`) and
the decode-ahead threads. Names in this document are **proposals**; JW names
things (#532) and picks from §10.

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
looks at where you are (the Develop photo and its pile, or the open stack, or
the Library position) and what is already decoded, and returns the ordered
list of photos worth decoding next: the current one, then ±1, ±2, … until
the memory budget runs out. It is recomputed every time the position changes.
Two or three decoder workers take the top entry that nobody is decoding yet.
A decode whose photo falls off the list is **cancelled**, at the next stop
point — between stages, between 10 MB chunks of the file read, between row
bands, and, once rawler is patched, between tiles inside the decompressor.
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
| `decode_rgb_image` (pipeline lib.rs:2156) | | the non-raw path from #334: decode, then banded convert + upload (`load_decoded_image`, 2386) |
| rawler 0.8 CRX (`decompressors/crx/mod.rs`) | | single-threaded loops: `process_tiles` → per tile → per plane → per subband (lines 190–262), then the decode proper in `decompress_crx_image` (419) over the same structure; no rayon in CR3 |
| `RawSource::new_from_shared_vec(Arc<Vec<u8>>)` (rawler 0.8 `rawsource.rs:43`) | | lets us read the file ourselves and hand rawler the bytes — the chunked read needs no patch |
| measured | logs | raw decode 515–835 ms for an R5 CR3 from the internal drive; a 45 MP JPEG 1994 ms (#334 moved it off the render thread) |

## 3. Design

### 3.1 Position and the wanted list

```rust
/// Where the user is, as the UI reports it (the same message the per-photo
/// scheduler's attention uses: `attention/set`).
pub struct Position {
    pub screen: Screen,                 // Develop | Stack | Library | Home
    pub current: Option<PathKey>,       // the Develop photo / the drawer's focus
    pub sequence: Vec<PathKey>,         // the pile in Develop; the open stack's frames; the Library's visible frames
    pub index: Option<usize>,           // where `current` sits in `sequence`
}

/// What is worth decoding next, best first. Pure: no I/O, no clock.
pub fn wanted(pos: &Position, decoded: &dyn Fn(&PathKey) -> Option<usize> /* bytes if cached */,
              budget_bytes: usize, bytes_of: &dyn Fn(&PathKey) -> usize) -> Vec<PathKey>
```

Order (JW, 2026-09-06: "I'm much more likely to go forward than back so
once we get past −2, it should probably be 2 forward for every one
backward, ie −2, −1, 1, 2, 3, 4 / −3, −2, −1, 1, 2, 3, 4, 5, 6"): `current`,
then `+1, −1, +2, −2`, then two forward for one back: `+3, +4, −3, +5, +6,
−4, +7, +8, −5, …`. Check: six entries beyond current are {−2…+4}, nine
are {−3…+6}, his two examples. "Forward" is the pile's order (next = +1).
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
(not LRU: the list *is* the recency), never the current photo. On leaving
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

### 3.3 Opening a photo

`open_image` becomes: set the position (current = this photo, the pile as
the sequence) → the list is recomputed → **await the current photo's result**
from the scheduler (a oneshot per path; a cache hit resolves at once) → the
render thread's `Msg::Load` as today. The current photo is always entry 0, so
it is decoded first, by the next free worker, pre-empting nothing but
cancelling whatever fell off the list. This keeps today's one awaited thing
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
| file read | our own read loop into a `Vec<u8>`, **10 MB chunks** (JW: "Can we do like 10mb at a time?"), then `RawSource::new_from_shared_vec` | per chunk; matters most on USB/HDD where the read is the long stage |
| between stages | `decode_raw`: after read, after header/metadata, after decompress, after profile; non-raw: after decode, before convert | per stage |
| row bands | the non-raw convert + banded upload (#334), our own CPU loops | per band |
| inside the decompressor | rawler CRX: per tile, then per plane (§3.5) | per plane ≈ ¼ of the decode |
| GPU upload | the banded `write_texture` in `load_decoded*` | per band (already banded for non-raws; the raw plane upload is one call today — leave it, it is ~60 ms) |

A cancelled decode returns `Err(Cancelled)`; the worker drops it, publishes
nothing, and takes the next entry. A cancelled *current* photo cannot happen
(it is always wanted) unless the user moved on, in which case the open was
superseded anyway.

### 3.5 The rawler patch

The decompressor has no stop point, and it is the big stage (most of the
515–835 ms). JW: patch rawler, "We'll submit it as a PR but for now keep our
branch."

- **After HDR WP1 lands** (rawler 0.8; Todos 2 is on it). Fork
  `storytold`-style: a public repo `rawler` under JW's GitHub, branch
  `cancel`, from the 0.8.0 tag. Workspace `Cargo.toml`:
  `[patch.crates-io] rawler = { git = "https://github.com/<jw>/rawler", branch = "cancel" }`.
  LGPL-2.1 as today; the fork is public, which the licence asks for.
- **The change** (small, upstreamable): a `cancel: Option<Arc<AtomicBool>>`
  on `RawDecodeParams` (it already carries per-decode options and is
  threaded to every decoder), a `RawlerError::Cancelled` variant, and a
  check in the CRX path at the start of each tile and each plane in
  `decompress_crx_image` (and the LJPEG/other paths later, same shape).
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

Before Phase 1, a pipeline example `decode_stages` prints per-stage times
for one real R5 CR3, five runs each, from the internal NVMe and from a USB
drive (JW has both): read (whole-file, and 10 MB-chunked), header +
metadata, CRX decompress, EXIF orientation, profile (DCP read + blend),
demosaic + upload (GPU, from the existing load path), and the 45 MP JPEG
path for comparison. Cold cache (a fresh file each run, or `FILE_FLAG_NO_
BUFFERING` on Windows) and warm. The table goes into this document's §4 and
decides which stop points Phase 1 ships: if the USB read is 1–3 s, the
chunked read is the stop point that matters; if decompress is 70% on NVMe,
the rawler patch is.

## 5. Files

| File | Change |
|---|---|
| `app/src-tauri/src/decodes.rs` (new; name §10) | `Position`, `wanted()`, the cache with a byte budget and farthest-first eviction, the worker pool (count from health), `CancelFlag`, the per-path result channel, `attention/set` subscriber |
| `app/src-tauri/src/main.rs` | `open_image`/`open_decode` use the scheduler; delete the retired items (§3.7); `decode_guarded` takes a `&CancelFlag` |
| `crates/pipeline/src/lib.rs` | `decode_raw(path, profile, cancel)`: chunked read → `RawSource::new_from_shared_vec`, stage checks, `Err(Cancelled)`; `decode_rgb_image` the same; band checks in the convert/upload loops |
| `crates/pipeline/examples/decode_stages.rs` (new) | §4 |
| `ui/library.js`, `ui/main.js` | `prefetch_decode` call removed; `attention/set` carries the Develop position (pile + index) — the same message per-photo-scheduling.md adds; `clear_decode_cache` → part of the position change |
| `Cargo.toml` (workspace) | Phase 2: `[patch.crates-io] rawler = { git = …, branch = "cancel" }` |
| fork `rawler` branch `cancel` | Phase 2: `RawDecodeParams.cancel`, `RawlerError::Cancelled`, CRX tile/plane checks; Phase 3: the PR |
| `docs/async.md`, `docs/app.md` | the decode-ahead paragraphs rewritten around the list |

## 6. Tests (fail first)

1. `wanted_orders_current_then_two_forward_for_one_back_and_stops_at_the_budget`
   (pure: a sequence of 20, index 8: the first 10 are [8, 9, 7, 10, 6, 11,
   12, 5, 13, 14] — i.e. after 6 beyond current the set is {−2…+4}, after 9
   it is {−3…+6}; a budget for 3 → [8, 9, 7]; at an edge of the sequence
   the missing side is skipped, not padded).
2. `wanted_skips_what_is_already_decoded_and_counts_it_against_the_budget`.
3. `wanted_is_empty_beyond_current_in_the_library_grid_and_empty_on_home`.
4. `recomputing_the_list_cancels_in_flight_decodes_that_fell_off_it` (fake
   decoder that blocks on a latch and reports its flag; step from 4 to 8:
   the decode of 2 is cancelled, 4 and 5 are kept if still within budget).
5. `the_cache_evicts_farthest_from_current_first_and_never_the_current`.
6. `budget_follows_available_memory_and_filling_the_cache_does_not_shrink_it`
   (inject a health sample; 40% of 4 GB with 93 MB entries → 17 entries,
   then another app takes 3 GB → 4; and with the cache holding 1.5 GB and
   available reported 1.5 GB lower, the budget is unchanged).
7. `worker_count_follows_cores_and_processor_score` (12 threads: 3 at 4.0,
   2 at 2.0, 1 at 0.5; 4 threads: never above 1… table in the test).
8. `open_image_awaits_only_the_current_photo_and_an_overtaken_open_says_superseded`
   (the existing #505/#507 tests re-pointed at the scheduler; A-B-A and the
   held arrow key).
9. `a_decode_stops_at_each_stop_point` (pipeline: a fake 50 MB file read
   through the chunked reader with the flag set after chunk 2 reads ≤ 30 MB;
   a flag set between stages returns `Cancelled` before the profile stage;
   a band loop stops within one band).
10. Phase 2: `a_crx_decode_cancelled_mid_way_returns_within_one_plane`
    (timed against the five-run baseline; SKIP without a CR3 in the corpus).
11. `a_moved_photo_leaves_the_list_and_its_decode_is_cancelled`.
12. ui-smoke: `the UI sends attention/set with the Develop position and never
    calls prefetch_decode`.

## 7. Phases

**0. Measure (½ day).** §4. Numbers into this document.

**1. The list, the cache, the workers, stage-level cancel (3 days).**
`decodes.rs`, `open_image` on it, the retirements, chunked read and stage/
band stop points in pipeline, the UI's position message. No rawler change.
Tests 1–9, 11, 12. Run the app: arrow through a pile forwards and backwards,
hold the key, A-B-A, a profile switch mid-open, leave and re-enter Develop;
watch memory in Task Manager stay under the budget.

**2. The rawler cancel patch (1 day, after HDR WP1).** Fork, branch, patch
dependency, CRX checks, test 10. Re-run §4: the cancel latency column.

**3. Upstream (½ day).** The PR, with the fork pinned until it merges.

## 8. Acceptance

- Stepping forward through a 12-frame pile of R5 CR3s with the list warm:
  every arrow press paints in ≤ 100 ms (today's decode-ahead hit, 30–60 ms,
  plus the upload).
- Holding →: the decodes of photos skipped over are cancelled within one
  stage (Phase 1) or one plane (Phase 2); the log shows `cancelled` lines and
  CPU in Task Manager does not pile up as it does today.
- Memory: with 8 GB available the cache holds ~34 raw decodes' worth of
  budget and never exceeds 40% of available; with 2 GB available, 8; the
  numbers are logged at each recompute.
- USB drive: the first open of a photo is not slower than today, and a
  skipped photo stops reading within 10 MB.

## 9. For JW (recommendations in brackets)

- **Q1. Direction bias.** Decided (JW, 2026-09-06): ±1, ±2, then two
  forward for one back (§3.1). Fixed, not learned from how he has been
  stepping.
- **Q2. The 40%** is of what would be free with an empty cache (§3.2), so
  only *other apps* move it. Re-shrinking the cache when another app takes
  memory means evicting decodes you may step back to. [evict on recompute
  only, never on a timer, so the cache shrinks when you move, not while you
  look]
- **Q3. Worker priority**: normal for ±1, below-normal beyond, or all normal?
  [as written: beyond ±1 below-normal, since nobody is waiting for it yet]
- **Q4. The fork's home**: a `rawler` fork under your GitHub account, branch
  `cancel`, public (LGPL). [yes; the PR cites it]

## 10. Names for JW to pick (proposals, 2–3 each; builders use none until he does)

| Thing | What it is, in one line | Candidates |
|---|---|---|
| the function | what to decode next, from the position and what's decoded | `wanted`, `next_to_decode`, `worth_decoding` |
| its output | the ordered list | `WantedList`, `DecodeQueue`, `Lookahead` |
| the position struct | where the user is | `Position`, `Viewing`, `Here` |
| the cache | decoded results within the memory budget | `Decoded` (as a store), `DecodeStore`, `Warm` |
| the workers | the 2–3 threads that decode | `Decoders`, `DecodePool`, `decode_workers` |
| the flag | tells a decode to stop | `CancelFlag`, `StopFlag`, `Abandon` |
| the error | a decode that stopped | `Cancelled`, `Abandoned`, `Stopped` |
| the module | `app/src-tauri/src/<name>.rs` | `decodes`, `lookahead`, `wanted` |
