# Concerns log

Observations worth remembering but not acting on yet — deliberately deferred,
not forgotten. Add an entry with real data when something looks off but isn't
worth fixing in the moment; revisit when there's appetite for the underlying
work. Newest first.

---

## 2026-08-22 — "Preview-first" Develop open: tried, reverted, worth revisiting differently

**The idea:** a cold Develop open is ~800 ms, almost all of it the rawler raw
decode. To make the frame appear immediately, show the camera's **embedded JPEG
preview** first (every CR3 carries a full-res one, extractable in ~200 ms with no
demosaic), then swap to our real render when the decode finishes. Shipped briefly
as commit `8187b4a`, then superseded by decode-ahead (`eacb700`).

**How it went (with data):**
- **Memory.** The embedded preview is full-resolution — 8192×5464. Uploaded as an
  RGBA texture that's **~179 MB per open**, plus the RGB→RGBA conversion and
  orientation-rotate each allocate another ~130–180 MB transiently. On a
  RAM-limited machine (JW's ~3 GB free) that thrashed to swap and **locked the app
  up** for ~70 s. Capping the preview to 2048 px fixed the lockup, but —
- **It didn't actually look right.** The embedded JPEG is *Canon's* rendering; our
  render is `camera_neutral` (or a chosen DCP). Two visible artifacts on swap:
  1. **Colour "pop"** — the camera JPEG is more contrasty/saturated than our
     render, so the picture visibly shifted colour when the real render replaced
     it (~1 s later). JW: "a really different version."
  2. **Geometry shift** — the embedded JPEG's crop/aspect (~1.4993) differs
     slightly from our demosaiced raw (4176×2793 ≈ 1.4952), so the image **nudged
     down-and-right** on swap.
- A cross-fade would soften (1) but does nothing for (2).

**Why it wasn't better:** both artifacts are *inherent to previewing the camera's
picture* rather than ours — it's a different image (different colour science,
different crop). That fights the app's fidelity premise, and no amount of
polishing the swap removes the geometry shift. Measured felt latency was ~300 ms
(capped) but with a pop+shift; decode-ahead gives ~30–60 ms for the common case
(stepping a stack) with **zero** pop/shift because the "preview" is our own render,
pre-decoded.

**What a revisit should do differently:** preview **our own render**, not the
camera's. Generate a small low-res version of *our* pipeline output once (during
the index pass, alongside the EXIF/stats passes), cache it, and show it instantly
on any open — sharpening to full-res with no colour pop and no geometry shift
(same rendering, same crop). That covers the one case decode-ahead misses: a
**cold jump to an un-neighboured frame**. The viewport plumbing for "show a
preview image, then swap" is deliberately left **dormant** in the tree —
`Viewport::load_preview` / `showing_preview`, the `params.vig_misc.w` bypass in
`display.wgsl`, and the `open_preview` command — so a revisit reuses the
mechanism and only changes the *source* (our render, not the embedded JPEG). This
is JW's "accumulate preview images" idea.

**Why deferred:** decode-ahead already makes the dominant workflow (open a stack,
step through it) instant, so the remaining gap (cold arbitrary opens) isn't
pressing. Revisit when it is — or when the local model / export work is touching
that pipeline anyway.

**Since #355 (2026-09-13):** the cold jump from a stack drawer to Develop is no longer
cold: after a 400 ms pause on a frame in the drawer the Library says so
(`attention/set`, screen `stack`, a three-frame window), and the wanted list decodes
that frame and its neighbours. In the app log, `open_image <file> — store hit` marks an
open that found its decode ready; a `decode <file> N ms` line without it is a cold one.

---

## 2026-08-09 — Pass-2 grouping can transitively chain a whole session into one stack

**What was seen:** In "Craggy Sunset June 23, 2026", `_T1A5247.CR3` (19:48:59)
and `_T1A5302.JPG` (19:57:42) — 59 frames, 9 minutes apart — ended up in the
*same* grouping. JW: "confused about why 5302 and 5247 would be in the same
group. It's ok but suboptimal."

**Root cause, confirmed directly** (an ad-hoc pair-distance measurement against
the real folder; the script was not kept): it isn't that those two frames look alike to each
other. Pass 2 (`cluster_items`, `crates/library/src/lib.rs`) unions any two
*runs* whose centroids are within `max_distance` (default 22/64) and within
`gap_secs * 4` (default 480s / 8 min) of each other — and does this pairwise
via union-find. Across a sunset, light drifts gradually, so each run tends to
look like its immediate time-neighbours even though the two ends of a long
sequence don't look alike at all. The chain — run1~run2, run2~run3, … —
transitively merges the entire 9-minute, 59-frame sequence into one stack, the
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
