# HDR WP2 — bracket-aware clustering, worked out to functions and tests

**Status:** v1 (2026-09-05), planner. Detail for WP2 of
@docs/design/hdr-merge-plan.md (v1.2). The builder should need no design
decisions beyond this document; anything it leaves open is listed in §9 with
a recommendation, and JW's calls go into todo #513.

Goal restated: a bracket (three R5 raws + the camera's JPG, detected by
`crates/library/src/brackets.rs`) is **one picture** to the clustering. It can
never be split across stacks, the 12-picture cap counts brackets as one, and
the collection tile shows that a stack holds brackets.

## 1. What the code does today (the parts WP2 touches)

| Step | Where | Fact that matters |
|---|---|---|
| Fingerprint a file | `fingerprint_one_inner`, `crates/library/src/lib.rs:663` | Builds `Frame { path, filename, captured, epoch, size, phash }` with **`epoch` = file mtime** and a `Signature { dhash, color[48] }` from the 320 px thumbnail, via the on-disk signature cache. No EXIF is read here. |
| Signature cache | `cached_signature`, lib.rs:263 | One file per frame under `%LOCALAPPDATA%\Storylight\signatures\<blake3(canon path, mtime, size)>.sig`, exactly **56 bytes** (8 dhash + 48 colour). Key = path + mtime + size. |
| Scan | `scan_collection_into`, lib.rs:516 | `par_iter` over files on the **index pool** (below-normal priority); each `(Frame, Signature)` is pushed into a `ScanBuffer`; the ticker thread clusters snapshots every ~1.2 s (`ScanBuffer::cluster`) and the end clusters the lot. Both call `cluster_items`. |
| Cluster | `cluster_items`, lib.rs:700 | Sort by `(epoch, filename)`; pass 1 grows runs (gap ≤ `gap_secs`=120 s, distance ≤ 22 to centroid or previous, cap `MAX_STACK`=12 unless `IDENTICAL`≤4); pass 2 unions run centroids within `gap_secs*4` of each other under the same cap; `build_grouping` per cluster. |
| Decorate | `apply_stored`, `app/src-tauri/src/library_cmds.rs:203` | Applies stored splits (`split_grouping`), merges, kept stacks (`extract_stack`), names, to a *fresh* clustering. Stored stacks themselves are read back by `read_stacks` with no clustering. |
| EXIF | `read_exif_under` (lib.rs:619) called by the EXIF pass (library_cmds.rs:1441) | Runs **after** the scan, on the index pool, writes `ExifFacts` JSON + `captured_at` to the catalog. `capture::read_exif` is header-only (rawler `get_decoder` + `raw_metadata` + the dimensions: a DNG's from its raw IFD, any other raw's from a `dummy` `raw_image`). |
| Brackets for the UI | `library_brackets`, library_cmds.rs:924 | Reads the catalog's `ExifFacts`, builds `brackets::Shot`s, calls `detect(shots, 2, 1.0)`, returns `path → BracketTag`. The UI (`bracketMap`) uses it for covers, badges, flag propagation. |
| UI thumbnail versioning | `renderCollection`, ui/library.js (`noteThumbVersions`) | **Uses `Frame.epoch` as the file's mtime** to version thumbnail URLs (#99). Changing `epoch`'s meaning without a replacement breaks cache busting after a file is edited. |

Measured costs (app log, `%LOCALAPPDATA%\Storylight\logs`):

- Cold fingerprint (raw decode for the thumbnail): **187 ms/frame** (Juniper Picnic 91, 161 frames, 2026-09-05), 210–222 ms/frame on 800–880-frame shoots.
- Warm fingerprint (signature cache hit): **0.3 ms/frame** (883 frames in 223 ms).
- `read_exif` alone: **3.2 ms/file** (EXIF pass on "into the orchard", 883 new in 2804 ms, 2026-08-22, not contending with a scan). When it ran concurrently with a cold scan it was 36–250 ms/file, which is contention, not its own cost.

So: adding an EXIF header read to fingerprinting costs +1.7% on a cold scan and would multiply a **warm** scan by ~10× if read every time (161 frames: 50 ms → 560 ms; 883 frames: 0.2 s → 3 s). The facts must therefore be cached with the signature (§2.2). The ~1 ms/file threshold in the plan is beaten only via the cache; a non-cached read is over it. **Measured, decided: cache it.**

## 2. Design

### 2.1 Frame carries capture facts; `epoch` becomes capture time

`crates/library/src/lib.rs`:

```rust
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Frame {
    pub path: String,
    pub filename: String,
    /// Capture time as text (local), from EXIF DateTimeOriginal; mtime when absent.
    pub captured: String,
    /// Capture time, unix seconds (EXIF; mtime fallback). Clustering sorts and
    /// measures gaps on this. WP2: was the mtime.
    pub epoch: i64,
    /// File mtime, unix seconds. What the UI versions thumbnail URLs by (#99).
    #[serde(default)]
    pub mtime: i64,
    pub size: u64,
    pub phash: String,
    /// Raw file (CR3/CR2/DNG/...) as opposed to a camera JPG etc.
    #[serde(default)]
    pub raw: bool,
    /// Metered EV at ISO 100 (`rawcheck::ev100`), None when the header lacks
    /// shutter/aperture/ISO. Not sent to the UI.
    #[serde(skip)]
    pub ev: Option<f64>,
}
```

`fingerprint_one_inner(p)`:

```rust
let md = fs::metadata(p).ok()?;
let (mtime_secs, size) = ...;                       // as today
let path = pathkey::from_path(p);
let rec = cached_record(&path, mtime_secs, size);   // §2.2: Signature + CaptureFacts
let epoch = rec.facts.captured_at.unwrap_or(mtime_secs as i64);
Some((Frame {
    filename, path, size,
    captured: local_text(epoch),
    epoch,
    mtime: mtime_secs as i64,
    raw: storylight_ingest::is_raw_path(p),
    ev: rec.facts.ev,
    phash: format!("{:016x}", rec.sig.dhash),
}, rec.sig))
```

UI: `noteThumbVersions` (and anything else reading `f.epoch` as a file version — grep `epoch` in `ui/*.js`; the known sites are `noteThumbVersions` and the drawer's epoch sort) switches to `f.mtime || f.epoch` for versioning and keeps `f.epoch` for ordering. Stored stacks (`read_stacks`) rebuild `Frame`s from catalog rows: set `epoch` from the row's `captured_at` when present, `mtime` from the row's mtime, so a re-opened collection orders the same way as a fresh scan.

`describe_collection` (cover/first/last by mtime) is untouched.

### 2.2 Signature cache v2: facts next to the signature, same key

`cached_signature` becomes `cached_record(path, mtime, size) -> CachedRecord { sig: Signature, facts: CaptureFacts }` with

```rust
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct CaptureFacts {
    pub captured_at: Option<i64>,   // EXIF DateTimeOriginal, local-as-UTC seconds (same reading as capture::read_exif)
    pub ev: Option<f64>,            // rawcheck::ev100 of the header facts
}
```

File format, by length (the **key does not change**: still blake3(canon path, mtime, size)):

- 56 bytes: v1, signature only (what every existing `.sig` is).
- 73 bytes: v2 = the 56 bytes, then `captured_at: i64 LE` (0 = none), `ev: f64 LE` (NaN = none), `raw: u8`.

Read: a 73-byte file returns both; a 56-byte file returns the signature and triggers one `read_exif` (3 ms), then the file is rewritten as v2. A miss decodes the thumbnail **and** reads the header, writes v2. So the only cost of WP2 on an existing library is one 3 ms header read per frame, once, on the next scan (883 frames ≈ 3 s, inside a scan that was already running). No cache-wide invalidation, no version bump of the key.

`read_exif` is called from inside `fingerprint_one_inner`, which already runs on the index pool inside the scan's `par_iter` with `catch_unwind` around it; `read_exif` is itself `catch_unwind`-guarded and refuses non-raw-looking files (`looks_like_raw`). For a JPG (`read_exif` returns `None` for non-raws today) use `capture::capture_time(p)` for the time and leave `ev = None`; a JPG never needs EV (it is a `Result`, never an input). **Never on a command's window thread** (CONTRIBUTING §6b): nothing here is reachable from a Tauri command except through `scan_collection_into`, which is `spawn_blocking`.

The answer to the plan's question "does the signature-cache key change?": **no**; the record grows, old records upgrade lazily on first read.

### 2.3 One place turns header facts into a `Shot`

`crates/library/src/brackets.rs`:

```rust
/// The detection constants, shared by the scan and `library_brackets`.
pub const WINDOW_SECS: i64 = 2;
pub const MIN_SPAN_EV: f64 = 1.0;

/// A `Shot` from what the catalog or the fingerprint cache holds.
pub fn shot_of(filename: &str, epoch: i64, raw: bool, ev: Option<f64>) -> Shot
pub fn shots_of_frames(frames: &[Frame]) -> Vec<Shot>   // uses Frame.{filename, epoch, raw, ev}
```

`library_brackets` switches to `shot_of` + the constants; `cluster_items` uses `shots_of_frames`. Two readings of the same header (the EXIF pass stores the catalog copy; the scan caches its own), one set of rules. They can differ only if a file changed between the two reads, in which case mtime changed and both re-read.

### 2.4 Cluster brackets as units

New in lib.rs, replacing the body of `cluster_items`:

```rust
/// One thing the clustering places: a loose frame, or a whole bracket.
struct Unit {
    members: Vec<(Frame, Signature)>,  // in epoch order; len 1 for a loose frame
    rep: Signature,                    // the Base frame's signature for a bracket
    first: i64,                        // members.first().epoch
    last: i64,                         // members.last().epoch
    bracket: Option<String>,           // BracketTag.id
}

fn collapse_brackets(items: Vec<(Frame, Signature)>) -> Vec<Unit> {
    // sort items by (epoch, filename)             — as today
    // tags = brackets::detect(&shots_of_frames(..), WINDOW_SECS, MIN_SPAN_EV)
    // group items by tags[filename].id where role != Ignored and id != "";
    //   everything else is a one-member Unit.
    // rep = the member whose role == Base (there is exactly one per bracket)
    // units sorted by (first, first member filename)
}

pub fn cluster_items(dir: &str, items: Vec<(Frame, Signature)>, params: &StackingParams) -> Vec<Grouping> {
    let units = collapse_brackets(items);
    let clusters: Vec<Vec<Unit>> = cluster_units(units, params);   // passes 1 and 2, verbatim logic over units
    clusters.into_iter().map(|c| {
        let mut g: Vec<(Frame, Signature)> = c.into_iter().flat_map(|u| u.members).collect();
        g.sort_by(|a, b| a.0.epoch.cmp(&b.0.epoch).then(a.0.filename.cmp(&b.0.filename)));
        build_grouping(dir, g.into_iter().map(|(f, _)| (f, 0u64)).collect())
    }).collect()
}
```

`cluster_units` is today's two passes with these substitutions, nothing else:

| Today (frames) | WP2 (units) |
|---|---|
| `item.0.epoch - prev.0.epoch > gap_secs` | `unit.first - prev.last > gap_secs` |
| `run.len() >= MAX_STACK` | `run.len() >= MAX_STACK` (units; a run of 12 brackets is 48 files and full) |
| `distance(&centroid(sigs), &item.1)` | `distance(&centroid(reps), &unit.rep)` |
| `distance(&prev.1, &item.1)` | `distance(&prev.rep, &unit.rep)` |
| pass-2 `a_end`/`b_start` epochs | last unit's `last` / first unit's `first` |
| `size[ri] + size[rj] <= MAX_STACK` | same, counting units |
| `tight`: every sig within IDENTICAL of the centroid | every `rep` within IDENTICAL of the centroid of reps |

`Ignored` frames (if `Role::Ignored` survives WP1) are one-member units like any loose frame: they still appear in a stack somewhere (the UI hides them), they just never bind a bracket. The `MAX_STACK` doc comment gains one line: "counts pictures: a bracket is one".

### 2.5 Stored splits, merges and stacks

`apply_stored` runs on the fresh clustering, whose `Frame`s carry `raw`/`ev`/`epoch`, so bracket membership is recomputable there.

- **Split inside a bracket** (`split_grouping`, lib.rs:844): after finding `idx`, compute `tags = detect(shots_of_frames(&g.frames))`; if `frames[idx-1]` and `frames[idx]` share a non-empty bracket id, move `idx` to the bracket's first index when the bracket's Base is at or after `idx`, else to one past its last index. If that makes the split a no-op (idx 0 or len), keep `g` whole. Log once per occurrence: `applog::proc("split inside bracket <id> moved to <filename>")`. A split is stored as `(key, filename)`; the stored row is left as is (it is re-interpreted every time), so no migration.
- **Merges**: a merge joins whole groupings; a bracket is never divided by one. Nothing to do.
- **Kept stacks** (`extract_stack`): JW's hand-made sets are authoritative and may hold one member of a bracket. Leave the data alone. The UI marks it (§2.7).

### 2.6 Partial snapshots and incremental scans

- `ScanBuffer::cluster` already goes through `cluster_items`; `detect` is re-run on every snapshot. A bracket seen with one or two members so far may be detected as not-a-bracket (needs ≥2 raws spanning ≥1 EV) and cluster as loose frames; when the third member arrives the next snapshot regroups them. The final result is the same function over the complete set, so it is right by construction. One test proves it (§4).
- Incremental scan (`skip` = files already in a stack): a bracket whose members were stacked in an earlier scan while a new member arrives later clusters the newcomer alone, as any late file does today. Known limit, noted in the plan's Accept; a Reset rescans everything.

### 2.7 UI

`ui/library.js`:

- `noteThumbVersions`: version by `f.mtime || f.epoch` (§2.1).
- Collection stack tile (`renderCollection`, where the tile's count badge is drawn): with `bracketMap` loaded, compute for the stack `ids = distinct non-ignored bracket ids among its frames`. `ids.length === 1` and every member of that id is in the stack → badge `HDR <n>` (same `.bracket-badge` class, top centre); `ids.length > 1` → `HDR ×<ids.length>`; a stack holding **fewer** members of an id than `tag.size` minus ignored → the badge gets a `split` modifier (`HDR 1/3`, title "This bracket is split across stacks") so a kept stack that divides a bracket is visible without being rewritten.
- `stackSheets` and `drawerFrames` are unchanged (they already pick the Base as cover and collapse members in the drawer).
- Nothing in the UI regroups (fuseBrackets is already gone, WP0).

## 3. Files and functions touched

| File | Change |
|---|---|
| `crates/library/src/lib.rs` | `Frame` + `mtime`, `raw`, `ev`; `cached_signature` → `cached_record` + `CaptureFacts` + v1/v2 read/write; `fingerprint_one_inner`; `Unit`, `collapse_brackets`, `cluster_units`, new `cluster_items`; `split_grouping` bracket snap; `MAX_STACK` comment. |
| `crates/library/src/brackets.rs` | `WINDOW_SECS`, `MIN_SPAN_EV`, `shot_of`, `shots_of_frames`. |
| `app/src-tauri/src/library_cmds.rs` | `library_brackets` uses the shared constants/`shot_of`; `read_stacks` fills `epoch` from `captured_at` and `mtime` from the row (check `Catalog::stacks_of` / the photos row for an mtime column; if there is none, `mtime = epoch` and the UI falls back). |
| `crates/catalog` | Only if the photos row lacks an mtime for `read_stacks`; otherwise nothing. No migration of stored stacks (JW: draft stacks may re-form; kept stacks stay). |
| `ui/library.js` | `noteThumbVersions`; tile badge; the `split` modifier. |
| `ui/index.html` | `.bracket-badge.split` style (dimmer, same place). |
| `docs/design/hdr-merge-plan.md` | WP2's Accept line: add the incremental-scan limit (§2.6). |

Not touched: the EXIF pass (still the catalog's source for `library_brackets` and Develop), `restore_exif_capture_times` (#165a; becomes moot once the scan no longer writes mtime as capture time — the builder may delete it in a later cleanup, not in WP2).

## 4. Tests (write them first; see each fail)

`crates/library/src/lib.rs`, module `grouping_key_tests` (existing helpers `run_of`, and a frame builder; add `bracketed(first_name, t, ev, sig)` producing three raws at `ev±2` 1 s apart and a JPG, with the same `Signature` offsets as real sets: the dark and bright wings get a colour vector 20 levels off the base so that **by look** they would not join the base).

1. `a_bracket_whose_wings_look_different_stays_one_stack` — one bracket plus two loose frames that look like each wing; result: the bracket is in one grouping and its four files are contiguous.
2. `a_bracket_straddling_two_lookalike_runs_lands_whole` — run A (6 frames, look X), the bracket (base looks X, wings look Y), run B (6 frames, look Y), all within the gap; the bracket is in exactly one grouping, with A (its base's look).
3. `max_stack_counts_pictures_not_files` — 13 identical-looking brackets 5 s apart → 2 groupings (12 + 1 brackets, 48 + 4 files); 12 → 1 grouping of 48 files. Also 10 brackets + 5 loose look-alikes → the cap applies to 15 units (two groupings).
4. `a_partial_snapshot_regroups_a_bracket_once_complete` — push the bracket's members into a `ScanBuffer` one at a time, clustering after each push; after the third raw and the JPG the bracket is one grouping; the final `cluster_items` over the complete set equals the last snapshot.
5. `a_split_inside_a_bracket_moves_to_its_edge` — `split_grouping` at the bracket's second raw moves the cut to the bracket's first file (Base after the cut) or past its JPG (Base before), and never divides it; splitting at a loose frame is unchanged (existing behaviour, keep as the control).
6. `epoch_is_capture_time_and_mtime_is_kept` — a fake record with `captured_at` ≠ mtime: `Frame.epoch` is the capture time and `Frame.mtime` the mtime (use a temp file and a seeded v2 cache record). **Not an env var** — process-wide env vars race between parallel tests (todo #506): split `cached_record` into `cached_record_in(dir: &Path, path, mtime, size)` and a public `cached_record(..)` that passes `sig_cache_dir()`; tests call the inner one with a temp dir.
7. `a_v1_signature_record_upgrades_to_v2_in_place` — write a 56-byte record, call `cached_record` with `read_exif` stubbed/unavailable (a non-raw temp file): the record is rewritten at 73 bytes with `captured_at` from mtime fallback and `ev = None`, and the signature bytes are unchanged.

`brackets.rs`: `shot_of_matches_library_brackets` — the same facts through `shot_of` and through the old inline code give the same `Shot` (then delete the inline code so the test is the only path).

ui-smoke (`tools/ui-smoke/checks.js`): `collection tile shows HDR n / HDR ×N / HDR 1/3 from bracketMap` — three groupings built in the test, `bracketMap` seeded, `renderCollection()`, assert the three badge texts; `thumb URLs version by mtime, not epoch` — a frame with `mtime` ≠ `epoch`, assert the `?v=` (or whatever `thumbSrc` appends) carries the mtime.

Trim at commit time per CONTRIBUTING §5 (keep 1–5 and the two ui-smoke checks; 6–7 may fold into one).

## 5. Acceptance (from the plan, made concrete)

Run on `<photo library>\<collection>\Juniper Picnic 91, 2026` after a Reset (so it is a cold-cache full scan):

- Script over the final `library_groupings` payload (or the `stacks` table): **0 of 40** bracket ids appear in more than one stack; every stack's cover (first frame, or `stackSheets`' pick) is a `Base`; every stack has ≤ 12 units.
- Before the EXIF pass finishes (watch the log for `exif pass DONE`), the partial stacks already show brackets whole (they come from the scan's own facts, not the catalog).
- Log the scan's `ms/frame` cold and warm; warm must stay ≤ 1 ms/frame (the v2 cache), cold within 10% of the 187 ms/frame baseline. State both.
- Draft stacks on other collections re-form on their next scan (accepted by JW 2026-09-05); say which collections you opened and that nothing errored.

## 6. Order of work (each step builds and its tests pass before the next)

1. `brackets.rs` constants + `shot_of`; `library_brackets` uses them. (Pure refactor, tests green.)
2. `Frame.mtime/raw/ev` + cache v2 + `fingerprint_one_inner`; UI `noteThumbVersions`; tests 6–7. Run the app: thumbnails still bust on edit; grouping unchanged except order (epoch is now capture time).
3. `collapse_brackets` + `cluster_units`; tests 1–4. Run on Sunrise; measure.
4. `split_grouping` snap; test 5.
5. Tile badges; ui-smoke checks.
6. Acceptance run; numbers into the PR; stage.

## 7. Risks

- **A JPG's capture time via `capture::capture_time`** uses kamadak-exif; a JPG with no EXIF falls back to mtime (seconds after its raws) and lands outside the 2 s window → the set is three raws, size 3, still one picture. Fine.
- **Frames with no EV** (manual lenses, a raw with no aperture): `tag_run` returns no bracket when any raw's EV is None; those sets cluster by look as today. Record the count of such frames on Sunrise (expect 0).
- **Two readings of the header** (scan cache vs EXIF pass) are the same function on the same bytes; a disagreement means a changed file, which changes mtime and both keys.
- **`Frame` is serialised to the UI** and into the `scan-partial` payloads; `ev` is `#[serde(skip)]` so payload size does not grow; `mtime` and `raw` add ~20 bytes per frame.

## 8. Not in WP2

- Reference-frame choice, merge UI, Ignored-role removal (WP1 decides), semantic zones, batch, the incremental-scan late-member case.

## 9. Open for JW (recommendations given; put into #513)

1. **Should an `Ignored` (unreadable Lightroom DNG) frame be hidden from the collection tile's count?** Recommendation: yes, the tile count excludes it, consistent with "pretend it doesn't exist" — but only if WP1 leaves `Ignored` in place; otherwise moot.
2. **Should a kept stack that splits a bracket be auto-repaired?** Recommendation: no (hand-made = authoritative), show `HDR 1/3`; JW can drag the rest in. Reverse if he says kept stacks may be rewritten.
