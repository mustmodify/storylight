# PLAN — GPU demosaic · thumbnail protocol · catalog + XMP

> **STATUS: FULLY IMPLEMENTED** (2026-08-08, commits `93e16c1`…`1d01b8b` + docs
> `15b786c`). All three workstreams landed: A (GPU demosaic), B (thumb://
> protocol), C (SQLite catalog, develop persistence, XMP sidecars, all five
> milestones). Kept for the reasoning and verified API facts — do not
> re-execute. Remaining loose end: the real-Lightroom sidecar interop test
> (C milestone 4's last step) has not been run against an actual LR install.

**For the implementing session.** This plan is self-contained: you do not need the
conversation that produced it. It was authored by Fable 5 with three deep-dive
agents that verified every external API claim against the local crate sources in
`%USERPROFILE%\.cargo\registry\src\` (wgpu 25.0.2, tauri 2.11.5, wry 0.55.1,
rusqlite 0.32.1, rawler 0.6.0). File:line references were accurate at commit
`5eb4b23`; re-verify with a quick read before editing — line numbers drift.

Read first: `README.md`, `ARCHITECTURE.md`, `docs/app.md`, `docs/async.md`.

## Working conventions (do these or suffer)

- **Kill the app before building** — the UI is embedded at compile time and the
  build fails while the exe runs: `taskkill //F //IM storylight.exe`, then
  `cargo build -p storylight`, then relaunch `target/debug/storylight.exe`.
- Syntax-check JS with `node -c ui/main.js ui/library.js ui/develop.js` before
  building (a JS typo otherwise costs you a full compile to discover).
- **Verify through the log**: `%LOCALAPPDATA%\Storylight\logs\storylight-YYYY-MM-DD.log`.
  `applog::perf(label, ms, budget)` promotes over-budget timings to WARN — each
  workstream below names the log lines that prove it works.
- Long operations must register in the task registry (`app/src-tauri/src/tasks.rs`:
  `tasks::start/progress/finish/fail`) — it feeds the header Tasks button.
- Vocabulary: the mid-level object is a **pile** (draft pile = clustering
  suggestion; kept pile = user decision). Code and ledger keys still say
  `grouping` — do not rename them.
- Do not break: partial scan streaming (`library://scan-partial` + the
  `scanGen` generation guard in ui/library.js), the isolated `index_pool` in
  crates/library, pick/reject flags (P/X/U in the loupe), the fly-together
  animations.
- Commit per milestone with descriptive messages. One workstream at a time; the
  app must build and run at every commit.

## Sequencing

Do the workstreams in this order — smallest risk first, and C's command-porting
is easier after B deletes `ingest_thumbs`:

1. **A. GPU demosaic** (crates/pipeline only; ~1 day)
2. **B. Thumbnail protocol** (app shell + UI; ~1 day)
3. **C. Catalog + develop persistence + XMP** (everything; several days, 5 milestones)

They are otherwise independent; if one blocks, skip ahead.

---

# A. GPU demosaic

**Goal:** replace the ~950 ms serial CPU half-res demosaic with a WGSL compute
pass (~1–3 ms expected on the RTX 2060), eliminating ~225 MB of transient CPU
allocations per photo open. `display.wgsl` and the render pass are untouched.

## Current state (verified)

- `crates/pipeline/src/lib.rs:283-340` — `Viewport::load_image`: rawler decode
  (line 284) → `demosaic_half` (291) → CPU f32→f16 loop (294-300) → Rgba16Float
  texture (302-311, usage `TEXTURE_BINDING|COPY_DST`) → `write_texture` (312-326)
  with unaligned `bytes_per_row = w*8` (legal for `write_texture`).
- `demosaic_half` (440-509): serial 2×2 superpixel; single black level
  (`blacklevel.levels[0]`), single white level, WB from `raw.wb_coeffs`
  normalized to green with `is_finite` guards (464-470), CFA as four string
  cases → `(r_off, b_off)` quad offsets (473-479), greens averaged, clamp
  `.min(1.0)`. The borrow fix is already in: `data: &[u16]` (445-451).
- Device: `DeviceDescriptor::default()` — **no** required_limits (115-146).
- `slcli` calls `demosaic_half` CPU-side at `crates/cli/src/main.rs:674` — keep
  the CPU fn public and unchanged.

## Verified API facts (wgpu 25.0.2 / wgpu-types 25.0.0)

- **Rgba16Float write-only storage textures are spec-guaranteed** — no Feature
  needed (wgpu-types `lib.rs:2848-2923`).
- R16Uint textures: `COPY_DST|TEXTURE_BINDING` valid; sampled in WGSL as
  `texture_2d<u32>` via `textureLoad` (no sampler).
- `Queue::write_texture` does **not** require 256-byte row alignment (only
  `copy_buffer_to_texture` does).
- `ComputePipelineDescriptor.entry_point` is `Option<&str>` in wgpu 25 — pass
  `Some("demosaic_half_cs")`.
- **`Limits::default().max_texture_dimension_2d = 8192` — the R5 Bayer plane is
  8280 px wide.** Without raising limits, texture creation validation-fails on
  JW's own camera. Fix in `Viewport::new`:
  ```rust
  required_limits: wgpu::Limits { max_texture_dimension_2d: 16384, ..Default::default() }
      .using_resolution(adapter.limits()),
  ```
  16384 is guaranteed on every DX12 FL11.0 adapter; `using_resolution` keeps
  WARP from failing device creation.
- No runtime fallback needed: every adapter reachable via `Backends::DX12` is
  FL11.0+ (full compute, 16k textures, rgba16float UAV writes). WARP works too
  (slowly) and is already flagged `is_software`.
- `device.poll(wgpu::PollType::Wait)` blocks until the queue drains — use it to
  wall-clock the dispatch.

## Design

**New shader `crates/pipeline/src/shaders/demosaic.wgsl`:**

```wgsl
struct DemosaicParams {                 // one 48-byte uniform (3 × 16-byte rows)
    wb: vec4<f32>,          // premultiplied gains (wr, 1.0, wb, 0) — normalization on CPU, exactly lib.rs:464-470
    black_range: vec4<f32>, // x = black, y = 1.0/range, zw unused
    cfa_dims: vec4<u32>,    // x = r_off packed (x | y<<1), y = b_off packed, z = half_w, w = half_h
};
@group(0) @binding(0) var bayer: texture_2d<u32>;                      // R16Uint, full sensor
@group(0) @binding(1) var out_img: texture_storage_2d<rgba16float, write>;
@group(0) @binding(2) var<uniform> dp: DemosaicParams;
@compute @workgroup_size(16, 16, 1)                                    // 256 = exactly the default invocation limit; don't go larger
fn demosaic_half_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= dp.cfa_dims.z || gid.y >= dp.cfa_dims.w) { return; }
    let base = vec2<u32>(gid.x * 2u, gid.y * 2u);
    // textureLoad(bayer, base + off, 0).x  → norm(v) = max((f32(v) - black) * inv_range, 0.0)
    // r at r_off, b at b_off, g = 0.5 * (the other two quad positions)
    // rgb = min(vec3(r,g,b) * dp.wb.xyz, vec3(1.0));
    // textureStore(out_img, vec2<i32>(gid.xy), vec4<f32>(rgb, 1.0));
}
```

Math must mirror `demosaic_half` bit-for-bit (modulo f16 storage rounding, which
both paths share) so before/after screenshots are indistinguishable.

**Rust:** a `DemosaicPass { pipeline, bind_layout, params_buf }` struct built
once in `Viewport::new` (bind layout: Uint texture / WriteOnly Rgba16Float
storage texture / 48-byte uniform; visibility COMPUTE). In `load_image`:

1. Time `rawler::decode_file` + `exif_orientation` → `decode_ms`.
2. Guard `raw.cpp == 1` (bail on linear-DNG RGB; the CPU path silently produced
   garbage there too — the GPU path should error honestly).
3. Borrow the u16 plane (same `RawImageData` match as now; Float raws keep the
   existing `*f as u16` conversion — do not "fix" it in this change).
4. CPU-compute black/range/WB gains/(r_off, b_off) → write the 48-byte uniform.
   Prefer `raw.camera.cfa.color_at(dy, dx)` (scan the 2×2 quad for color 0 = R,
   2 = B; RGGB fallback) over the string match — handles shifted pattern origins.
5. Transient R16Uint Bayer texture (full_w × full_h, `TEXTURE_BINDING|COPY_DST`);
   `write_texture(bytemuck::cast_slice::<u16, u8>(data), bytes_per_row = Some(full_w * 2))`
   → `upload_ms`. Drop the texture after submit (wgpu defers destruction).
6. Working texture now needs `TEXTURE_BINDING | STORAGE_BINDING` (**currently
   lacks STORAGE_BINDING** — line 309; without it the compute bind group fails
   validation). COPY_DST can go once the CPU upload is deleted.
7. Encode: `begin_compute_pass` → set pipeline/bind group →
   `dispatch_workgroups(half_w.div_ceil(16), half_h.div_ceil(16), 1)` → submit →
   `device.poll(PollType::Wait)` → `demosaic_ms`.
8. Rebuild the display bind group exactly as before (329-337). Delete the
   f32→f16 loop and the CPU `write_texture`.
9. Return `LoadStats { width, height, decode_ms, demosaic_ms, upload_ms }`
   (pipeline crate stays applog-free).

**Shell (`app/src-tauri/src/main.rs` `open_image`, lines 138-154):** destructure
`LoadStats`; emit three `applog::perf` lines — `"raw decode <name>"` budget
1200 ms, `"bayer upload"` budget 150 ms, `"gpu demosaic (half)"` budget 100 ms —
keep the existing total line (drop its budget to ~1300 ms). Keep the
`OpenResult` shape (`decode_ms` = total) so ui/develop.js needs no change.

## Gotchas

- The 8192-limit fix (required_limits) is **mandatory** — first thing to do.
- `textureLoad` on `texture_2d<u32>` returns `vec4<u32>`; take `.x`, cast `f32()`.
  No sampler anywhere in the compute pass.
- `wb_coeffs` is RGBE order; entries can be NaN/0 — keep the CPU-side guards;
  never pass raw coefficients to the shader.
- Don't touch the 96-byte display uniform or its six-vec4 contract.
- Half dims truncate odd rows/cols (`full/2`) — keep for parity with CPU.
- `exif_orientation` re-opens and re-parses the file; it lands inside
  `decode_ms` — expected, don't chase it as a bug.
- Full-res readiness: a later `demosaic_full_cs` entry point shares the module
  and bind layout; nothing in the half-res design assumes half-res except the
  uniform dims and dispatch. If full-res-on-zoom lands soon, consider keeping
  the Bayer texture in `ImagePlane` (91 MB VRAM) — decide explicitly.

## Verification

- Log shows the three new split lines; `gpu demosaic (half)` in single-digit to
  low-tens ms (was ~950); total dominated by decode. `GPU adapter:` line still
  appears; `viewport init` under its 800 ms budget (a failed limits request
  errors out of `Viewport::new` → "viewport not ready" in the UI = regression).
- Visual parity: same CR3 before/after (git stash toggle), default params —
  indistinguishable screenshots. Check a portrait (rotated) file: orientation
  still comes from the display UV swizzle.
- Add a `#[test]` in crates/pipeline asserting the (r_off, b_off) derived for
  RGGB/BGGR/GRBG/GBRG matches `CFA::color_at` output.
- Task Manager: peak private bytes on photo open drops ~225 MB.
- Debug build: no wgpu validation errors on open.
- `cargo build -p storylight-cli` still compiles (slcli uses the CPU fn).

---

# B. Thumbnail protocol (`thumb://`)

**Goal:** kill base64 data-URI thumbnails. Serve the existing on-disk JPEG
cache over a Tauri custom URI scheme; delete the entire JS thumb machinery
(`thumbCache`, `loadThumbs`/`pumpThumbs`, `ensureThumbs`); imgs get a real `src`
at render time with `loading="lazy"`. Also make the thumb cache write atomic.

## Verified API facts (tauri 2.11.5 / wry 0.55.1)

- Use **`register_asynchronous_uri_scheme_protocol`**. Critical thread fact:
  even the async variant's *closure* runs on the Windows UI/message-loop thread
  (wry `webview2/mod.rs:953-1027`); the sync variant would freeze the app per
  thumbnail. In the closure do nothing but capture `request.uri().to_string()`
  and the responder, then `tauri::async_runtime::spawn`.
- `UriSchemeResponder::respond` consumes self and **must be called exactly once
  on every code path** — an early return without responding leaves the WebView2
  deferral pending forever.
- URL shape: the webview requests `http://thumb.localhost/?...` (Windows,
  `use_https_scheme` defaults false and tauri.conf.json doesn't set it), but the
  Rust handler sees the workaround-reverted `thumb://localhost/?...` — parse
  that. `tauri::http::Response` and `tauri::Url` are re-exported; no new deps
  for parsing.
- CSP is `null` in `app/src-tauri/tauri.conf.json` — no config change needed.
  Scheme name `thumb` is free (`tauri`/`asset`/`ipc` are taken).
- WebView2's disk-cache honoring of `Cache-Control` on custom-scheme responses
  is inconsistent (WebView2Feedback #4687) — set the header anyway; Chromium's
  per-document in-memory image cache dedups by URL regardless, and a "miss"
  costs one ~45 KB `fs::read` from our own disk cache.
- Pages are `http://tauri.localhost`, thumbs `http://thumb.localhost` —
  cross-origin. Plain `<img>` is fine (not CORS-gated); a future `fetch()` of
  thumbs would need an `Access-Control-Allow-Origin` header.

## Design

**Rust (`app/src-tauri/src/main.rs` builder chain):**

```rust
.register_asynchronous_uri_scheme_protocol("thumb", |_ctx, request, responder| {
    let uri = request.uri().to_string();
    tauri::async_runtime::spawn(async move {
        // parse tauri::Url → query_pairs: path (percent-decoded), px (clamp 16..=1024, default 320)
        // 1) fast path: spawn_blocking(ing::thumbnail_cache_try(&path, px)) — cache read only, no permit
        // 2) miss: acquire THUMB_GEN_SEM (tokio::sync::Semaphore, const_new(4)),
        //    spawn_blocking(ing::thumbnail_cached(&path, px))  // re-checks cache = dedup for races
        // 3) Ok → 200, Content-Type: image/jpeg, Cache-Control: public, max-age=604800, immutable
        //    Err → 404 empty, NO Cache-Control (removable-card paths must recover after re-insert)
    });
})
```

Semaphore rationale: cold generation is ~50–150 ms each; 4 permits keeps a
first-scroll of ~40 tiles from saturating disk/CPU, while cache hits never
queue behind cold decodes (no permit on the fast path).

**crates/ingest:** add `pub fn thumbnail_cache_try(path, max_px) -> Option<Vec<u8>>`
(extract the read half of `thumbnail_cached`, lib.rs:356-363); make the cache
write atomic — write `{k}.jpg.tmp.{pid}` then `fs::rename` over `{k}.jpg`
(atomic on Windows) — the current bare `fs::write` (lib.rs:368) leaves a
partial-read window under parallel protocol requests.

**Cargo:** app crate adds `tokio = { version = "1", features = ["sync"] }`
(already in the tree via tauri); **remove `base64` and `rayon`** from the app
crate (verify `cargo tree -i rayon` first). Delete `ingest_thumbs`
(ingest_cmds.rs:130-157) and its `generate_handler!` entry.

**JS:** helper in main.js near `esc()`:

```js
const thumbSrc = (path, px = 320) =>
  `http://thumb.localhost/?path=${encodeURIComponent(path)}&px=${px}`;
```

Every thumb img becomes `<img class="thumb ph" loading="lazy" decoding="async"
src="${esc(thumbSrc(p))}" ...>` — **`esc()` matters, the URL contains `&`**.
Placeholder shimmer removal via two delegated **capture-phase** listeners
registered once (load/error don't bubble):

```js
document.addEventListener("load",  (e) => { if (e.target.matches?.("img.thumb")) e.target.classList.remove("ph"); }, true);
document.addEventListener("error", (e) => { /* leave .ph — it is the 404 placeholder */ }, true);
```

Then delete: `thumbCache`/`thumbCachePut` (main.js ~149-157), the observer/queue/
pump block (main.js ~461-515), `ensureThumbs` (library.js ~1310-1319), all
`loadThumbs()` call sites (main.js ~210; library.js ~142, 414, 727, 1530).

Render sites that just gain `src` at render time (keep `class="thumb ph"`):
`stackSheets` img (library.js ~92 — covers catalog stacks AND home piles; **keep
`data-path`**, hover-scrub reads it), collection-card cover (~122), loupe frame
grid (~498), slideshow layers a+b (~1387-1388), stack-strip snips (~1394), home
photo tile (~1504), import event grid (main.js ~248-249 — **keep `data-file`**,
the shift-click split reads it).

**Hover-scrub (`wireStackScrub`)**: preload-then-swap replaces await-ensureThumbs:
```js
const url = thumbSrc(chosen[third]);
const im = new Image();
im.onload = () => { if (last === third) topImg.src = url; };
im.src = url;
```
pointerenter warm-up: `chosen.forEach(p => { new Image().src = thumbSrc(p); })`;
pointerleave restores `topImg.src = thumbSrc(origSrcPath)`.

**Slideshow (`wireSlideshow`)**: `swapTo(path)` sets `back.src = thumbSrc(path)`
and crossfades inside `back.onload` (guard `tile.isConnected`; handle
`back.complete` immediately-cached case).

`renderCollectionLive`'s ghost harvest and the drag ghosts work unchanged —
`img.src` is now a URL, valid in `background-image` and `cloneNode`.

## Verification

- DevTools (right-click → Inspect in debug builds): Network tab shows
  `http://thumb.localhost/` 200s with `image/jpeg` + Cache-Control; console
  `document.querySelectorAll('img.thumb[src^="data:"]').length === 0`.
- Hover a stack: thirds swap with no empty-img flash; leave restores instantly.
  Slideshow crossfades. Stack-drag ghost and fly-ghosts still show images.
- Bogus path → tile keeps the `.ph` shimmer, no unhandled errors, 404 not cached.
- Delete `%LOCALAPPDATA%\Storylight\thumbs`, open a big collection: concurrent
  generations never exceed 4, UI stays responsive, warm re-scroll is instant.
- `grep -rn "thumbCache\|loadThumbs\|pumpThumbs\|ensureThumbs\|ingest_thumbs" ui app/src-tauri/src`
  → nothing. `cargo tree` shows app crate free of base64/rayon.

---

# C. Catalog (SQLite) + develop persistence + XMP sidecars

**Goal:** replace the single JSON ledger (parsed + pretty-rewritten in full on
every keystroke; silently zeroed on corruption) with a WAL-mode SQLite catalog;
make Develop edits persist per photo; write/read Lightroom-compatible XMP
sidecars. Five milestones, each independently shippable.

## Current state (verified highlights)

- `crates/ingest/src/lib.rs:592-640` `struct Ledger`; `:688-707` load/save —
  `load_ledger` silently defaults on ANY parse error, `save_ledger` is a
  non-atomic whole-file pretty rewrite. Call sites enumerated: ~13 in
  ingest_cmds.rs, ~20 in library_cmds.rs (see grep `load_ledger|save_ledger`).
  Notables: `library_set_flag` fires per P/X keystroke; the scan-progress
  ticker re-loads the whole ledger every ~1.2 s partial tick (library_cmds.rs
  ~:135); `record_recent_photo` fires on every develop open AND arrow-step.
- Develop edits are **not persisted**: `DevelopEdit` (main.rs:158-184,
  Deserialize-only) → `set_params` → GPU. ui/develop.js drives it from slider
  `input` events via `pushDevelop()`; `resetDevelop()` zeroes on every photo
  open (callers: ui/main.js ~724, ui/library.js ~1203, ~1250).
- The repo's own SPEC already commits to `.slcat` SQLite + XMP (SPEC.md:105-106,
  125, 137-143; docs/architecture/data.md:68-74).

## Verified API / interop facts

- **rusqlite 0.32 `features=["bundled"]`** — vendored sqlite3.c, zero system
  deps, already in the local registry cache (builds offline). Synchronous API
  matches Tauri's mostly-sync commands; sqlx rejected (async pool + build-env
  cost, no benefit for one-row-per-gesture writes).
- `Connection` is `Send` but **not `Sync`** — hold it in a `Mutex`, which is the
  exact `app.manage(AppState{ viewport: Mutex<...> })` pattern main.rs already
  uses.
- Pragmas on open: `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`
  (`Connection::pragma_update`). WAL = crash-safe, readers-don't-block-writer —
  the anti-Lightroom-lock-file property, and it fixes the ticker's per-tick
  ledger parse.
- **Lightroom flag interop:** since LR Classic 13.2 (Feb 2024) LR reads/writes
  pick flags in XMP as `xmpDM:pick` (1/0/-1) + `xmpDM:good` (True/False,
  *removed* when unflagged). Older LR: flags are catalog-only. Ratings/labels/
  keywords: `xmp:Rating`, `xmp:Label`, `dc:subject` + `lr:hierarchicalSubject`.
- LR reads `.xmp` **sidecars only for proprietary raws**; JPEG/TIFF/DNG expect
  embedded XMP — don't promise LR interop for non-raw files.
- **`crs:Temperature` is absolute Kelvin for raws; Storylight temp/tint are
  −100..100 relative — do NOT write them to crs** (would corrupt LR's WB).
  Write: Exposure2012 (stops, direct), Contrast/Highlights/Shadows/Whites/
  Blacks2012, Vibrance, Saturation (−100..100, direct), `crs:ProcessVersion="11.0"`.

## Design

**New crate `crates/catalog`** (rusqlite bundled, serde, serde_json, anyhow,
chrono; plus `storylight-ingest` as a dep — the `Ledger` struct is the migration
source type). Exposes `Catalog { conn: Mutex<Connection> }` with
`open_default()` → `%APPDATA%\Storylight\catalog.slcat` (pragmas, schema,
migrate-from-JSON if needed) and typed accessors per concern (settings, flags,
imports, names by scope, merges/splits by scope, piles, recents, develop
edits, dirty-sidecar queue). App manages `CatalogState` in setup.

**Schema v1** (from the groundwork agent, plus the label tables JW requested):

```sql
CREATE TABLE meta      (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE settings  (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE collections (
  id INTEGER PRIMARY KEY,
  path TEXT NOT NULL UNIQUE COLLATE NOCASE,
  name TEXT NOT NULL,
  source TEXT NOT NULL DEFAULT 'registered' CHECK (source IN ('import','registered')),
  created_at INTEGER NOT NULL DEFAULT (unixepoch()));
CREATE TABLE photos (
  id INTEGER PRIMARY KEY,
  path TEXT NOT NULL UNIQUE COLLATE NOCASE,
  collection_id INTEGER REFERENCES collections(id) ON DELETE SET NULL,
  filename TEXT NOT NULL,
  mtime INTEGER, size INTEGER,
  flag INTEGER NOT NULL DEFAULT 0 CHECK (flag IN (-1,0,1)),
  label_slot INTEGER REFERENCES labels(slot) ON DELETE SET NULL,  -- color label; NULL = none
  updated_at INTEGER NOT NULL DEFAULT (unixepoch()));
CREATE INDEX idx_photos_collection ON photos(collection_id);
CREATE TABLE labels (       -- JW requirement: NAMEABLE color labels, per-catalog
  slot INTEGER PRIMARY KEY CHECK (slot BETWEEN 1 AND 8),
  color TEXT NOT NULL,      -- swatch: 'red','yellow','green','blue','purple',...
  name TEXT NOT NULL);      -- the MEANING: 'Good', 'Come back to this', ...
CREATE TABLE imports (key TEXT PRIMARY KEY, destination TEXT NOT NULL,
  imported_at TEXT NOT NULL, file_count INTEGER NOT NULL, verified INTEGER NOT NULL,
  content_hash TEXT NOT NULL, copies TEXT NOT NULL DEFAULT '[]');
CREATE TABLE names  (scope TEXT NOT NULL CHECK (scope IN ('event','grouping')),
  key TEXT NOT NULL, name TEXT NOT NULL, PRIMARY KEY (scope, key));
CREATE TABLE merges (id INTEGER PRIMARY KEY, scope TEXT NOT NULL, keys TEXT NOT NULL); -- keys = JSON array, opaque
CREATE TABLE splits (scope TEXT NOT NULL, key TEXT NOT NULL, filename TEXT NOT NULL,
  PRIMARY KEY (scope, key, filename));
CREATE TABLE piles  (id INTEGER PRIMARY KEY,
  collection_id INTEGER NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
  name TEXT, created_at INTEGER NOT NULL DEFAULT (unixepoch()));
CREATE TABLE pile_members (pile_id INTEGER NOT NULL REFERENCES piles(id) ON DELETE CASCADE,
  filename TEXT NOT NULL, PRIMARY KEY (pile_id, filename));
CREATE TABLE recents (kind TEXT NOT NULL CHECK (kind IN ('collection','photo')),
  path TEXT NOT NULL COLLATE NOCASE, viewed_at INTEGER NOT NULL, PRIMARY KEY (kind, path));
CREATE TABLE develop_edits (
  path TEXT PRIMARY KEY COLLATE NOCASE,
  params TEXT NOT NULL,                 -- DevelopEdit as JSON, UI units; new sliders additive via serde(default)
  params_version INTEGER NOT NULL DEFAULT 1,
  updated_at INTEGER NOT NULL,
  xmp_dirty INTEGER NOT NULL DEFAULT 1);
```

**Labels detail (JW requirement, schema-only for now — no labeling UI yet):**
app-level *default* label names live in `%APPDATA%\Storylight\label-defaults.json`
(seeded on first run: e.g. red="Reject-ish", green="Good", blue="Come back to
this" — pick sensible starters); each new catalog copies the defaults into its
`labels` table, which the user can later rename per catalog without touching
the defaults. Renaming a label never touches photos (they reference the slot).
XMP writes the **name string** as `xmp:Label` — Lightroom's own custom label
sets match on the name, so custom names round-trip. Build the schema + seeding
now; the labeling UI/hotkeys are a later feature.

**Migration** (inside `open_default`, when catalog absent + ledger JSON present):
one transaction in FK order — settings → collections (from `imports[*].destination`
source='import', then `ledger.collections` source='registered', dedupe NOCASE) →
imports → names (both scopes) → merges/splits (keys migrated verbatim as opaque
strings — do NOT relate them to photos) → piles + members (resolve collection_id
by NOCASE path; skip + log orphans) → photos rows from `flags` (collection by
longest-prefix match, else NULL) → recents (synthesize descending `viewed_at`
from list order) → labels from defaults → `meta.migrated_from`; commit; **then**
rename the ledger to `ingest-ledger.json.migrated` (rename LAST — a crash
mid-migration leaves the JSON intact and the partial DB is deleted-and-retried).
Never re-migrate if the DB exists. Unit-test against a fixture copied from the
real ledger.

**Command port:** ingest_cmds.rs and library_cmds.rs command-by-command to
`State<CatalogState>`; the pure helpers in crates/ingest (`apply_splits`,
`apply_merges`, `decorate`, `record_merge`…) change signatures from
`&Ledger`/`&mut Ledger` to plain maps/vecs the command fetches — algorithms
untouched. `set_flag` becomes one UPSERT. Delete `load_ledger`/`save_ledger`
when nothing references them.

**Develop persistence:**
- main.rs: derive `Serialize + Clone` on `DevelopEdit`; extract the edit→params
  mapping (main.rs ~191-212) into `fn apply_edit(&mut Viewport, &DevelopEdit)`
  shared by `set_params` and `open_image`; new command
  `develop_save(catalog, path, edit)`; `open_image` loads the stored edit,
  applies it before the final render, returns `edit: Option<DevelopEdit>` in
  `OpenResult`.
- ui/develop.js: `currentDevelopPath`; **save on `change` (slider release) —
  never on `input`** (fires per drag pixel); the dblclick-reset and
  section-reset paths must also trigger the save; `saveDevelop()` debounces
  ~400 ms → `invoke("develop_save", ...)`; new `applyDevelop(edit)` sets
  developState + sliders + readouts WITHOUT invoking set_params (backend
  already rendered with it). Callers change to
  `res.edit ? applyDevelop(res.edit) : resetDevelop()`, and flush any pending
  save before switching photos (openInDevelop / stepDevelop).

**XMP sidecars:** raw basename + `.xmp`, written atomically (temp + rename) by a
background debounce thread (~2 s, drains `xmp_dirty` rows + dirty flags; flush
on close — register it in tasks.rs if a drain is ever slow). Content: minimal
LR-correct sidecar — `xmp:Rating`, `xmp:Label` (label NAME string), `xmpDM:pick`
+ `xmpDM:good`, `dc:subject`, crs mappings listed above (NO Temperature/Tint),
plus a `storylight:` namespace (`http://storylight.app/xmp/1.0/`) carrying
`storylight:Flag`, `storylight:ParamsVersion`, and `storylight:Params` = the
full DevelopEdit JSON (the authoritative round-trip payload; crs is interop-only).
Reader (quick-xml or roxmltree): on import and on library_scan, for files with
a sidecar and no fresher DB row — prefer `storylight:*`, fall back to
`xmpDM:pick`/`xmp:Rating`/`xmp:Label`. Foreign (LR-authored) sidecars: merge our
properties into the existing `rdf:Description`, preserving unknown attributes;
if unparseable, back it up as `.xmp.storylight-bak` first.

**Corruption/rollback:** `PRAGMA integrity_check` on open; on failure rename to
`catalog.slcat.corrupt-<timestamp>`, fresh schema, rebuild collections by
walking the library root, re-seed flags/edits from sidecars on next scans.
Breadcrumb `%APPDATA%\Storylight\library-root.txt` written on every settings
save (the DB can't be the only place that knows where the library is).
Rotating backup on clean exit: `VACUUM INTO 'catalog.slcat.bakN'`, keep 3
(tauri `RunEvent::Exit` / `WindowEvent::CloseRequested`).

## Gotchas

- The scan ticker thread needs decoration data per partial tick — **pre-fetch
  the maps once before spawning the ticker** (they can't change mid-scan)
  instead of hitting the Mutex at 12 fps.
- `ingest_import` deliberately loads twice (before/after the long copy) so a
  name typed during the copy isn't clobbered — preserve as two short
  transactions.
- Flags are keyed by LOWERCASED absolute path today; the prefix filter in
  `library_flags` must stay case-insensitive (`LIKE ? COLLATE NOCASE`, or keep
  normalizing to lowercase on insert).
- Keep `serde(default)` on DevelopEdit — it's the whole reason params are JSON,
  not columns (new sliders are additive, no migration).
- `library_name_grouping` writes through to `pile.name` by anchor-membership
  (library_cmds.rs ~216-223) — port that double-write or Home pile names regress.
- Tauri args arrive camelCased from JS.
- rusqlite Connection: `Mutex`, never `&Connection` across threads.
- The old save path was non-atomic and self-destructive on parse errors — the
  migration must run before any new code could touch the JSON.

## Verification (per milestone)

1. **Crate + migration:** `cargo test -p storylight-catalog` (fixture ledger);
   run app once → `ingest-ledger.json.migrated` exists;
   `sqlite3 %APPDATA%\Storylight\catalog.slcat "select count(*) from photos; pragma journal_mode;"`
   → migrated rows, `wal`.
2. **Ported commands:** rename an event, flag P/X, create a pile, check Home
   recents — each lands in SQL immediately; the `.migrated` file never changes.
3. **Develop persistence:** move Exposure, release, ~1 s →
   `select params from develop_edits;` shows JSON; relaunch app, reopen photo —
   renders edited on first paint AND sliders sit at saved values; prev/next
   keeps per-photo edits separate.
4. **Sidecars:** `.xmp` appears next to the raw ~2 s after a release; contains
   `xmpDM:pick`, `xmp:Rating`, `crs:Exposure2012`, `storylight:Params`. Real
   interop test: import raw+xmp into JW's Lightroom Classic — rating (and on
   LrC ≥13.2, the flag) appear; Develop shows approximate values.
5. **Crash safety:** `taskkill` right after a flag keystroke → relaunch, flag
   survived (WAL). Truncate catalog.slcat → app renames `.corrupt-*`, rebuilds,
   re-seeds from sidecars, applog records it. Rapid P/X culling: applog shows
   set_flag round-trips in single-digit ms.

**Afterwards:** update `docs/architecture/data.md` (it currently documents the
JSON ledger and says "there is no catalog database yet"), `docs/app.md`'s gap
list, and `README.md`'s "There is no catalog" bullet.

---

## Definition of done (all workstreams)

- App builds warning-clean and runs; every feature listed in docs/app.md still
  works (import, grouping + partial streaming, piles, loupe + P/X flags, Home,
  Develop sliders).
- The log shows: gpu demosaic single-digit ms; no `data:` thumbnails; set_flag
  single-digit ms; grouping partials still stream on cold collections.
- Docs updated (app.md, data.md, async.md memory-status list, README).
- Commits tell the story; nothing is committed that doesn't build.
