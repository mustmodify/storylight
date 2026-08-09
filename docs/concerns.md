# Concerns log

Observations worth remembering but not acting on yet — deliberately deferred,
not forgotten. Add an entry with real data when something looks off but isn't
worth fixing in the moment; revisit when there's appetite for the underlying
work. Newest first.

---

## 2026-08-09 — Pass-2 grouping can transitively chain a whole session into one pile

**What was seen:** In "Craggy Sunset June 23, 2026", `_T1A5247.CR3` (19:48:59)
and `_T1A5302.JPG` (19:57:42) — 59 frames, 9 minutes apart — ended up in the
*same* grouping. JW: "confused about why 5302 and 5247 would be in the same
group. It's ok but suboptimal."

**Root cause, confirmed directly** (`crates/library/examples/pair_distance.rs`
against the real folder): it isn't that those two frames look alike to each
other. Pass 2 (`cluster_items`, `crates/library/src/lib.rs`) unions any two
*runs* whose centroids are within `max_distance` (default 22/64) and within
`gap_secs * 4` (default 480s / 8 min) of each other — and does this pairwise
via union-find. Across a sunset, light drifts gradually, so each run tends to
look like its immediate time-neighbours even though the two ends of a long
sequence don't look alike at all. The chain — run1~run2, run2~run3, … —
transitively merges the entire 9-minute, 59-frame sequence into one pile, the
same mechanism that's *supposed* to let "turn away and come back to the same
subject" land in one stack.

**Why deferred:** JW likes the "chain of related images" idea in principle —
this is the intended revisit-merge behavior working as designed, just biting
on a slowly-drifting scene. Splitting it manually already works today; there
was no urgency to change global thresholds (blunt, affects every collection)
or add chain-length capping (targeted, but real design work) without more
data on how often this actually bothers real culling sessions.

**Options on the table, if revisited:**
- Tighten `max_distance` / the `gap_secs * 4` reach — cheapest, but global and
  blunt; risks losing legitimate revisit-merges elsewhere.
- Cap total chain span (time or frame count) specifically — targets this
  failure mode without touching the revisit case, but is new logic to design
  and tune.
- The real fix per `docs/SPEC.md` §L-5.9b: replace the hand-rolled dhash +
  4×4 color-grid descriptor with CLIP embeddings (ONNX/DirectML, fully
  local). Meaningfully more accurate, but a real feature, not a tweak — see
  `docs/architecture/library.md`'s "Known gaps".

**Related:** `docs/architecture/library.md` (Grouping: two passes, and why),
`crates/library/examples/grouping_sweep.rs` (threshold tuning against a real
collection).
