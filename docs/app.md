# Storylight app — what exists today

Companion to [SPEC.md](SPEC.md) (what we intend) and [slcli.md](slcli.md) (the
CLI). This file is what is *actually built*, why it is shaped that way, and
where the sharp edges are. Written for whoever — human or model — picks this up
next.

**Run it:** `cargo build -p storylight` then `target/debug/storylight.exe`.
There is no `tauri dev` step; the UI is plain HTML/JS in `ui/`, embedded into
the binary at compile time, so **a UI-only change still needs a rebuild**, and a
rebuild fails with "Access is denied" while the app is running — kill it first.

**⚠ Agent/CI landmine — MSIX AppData virtualization.** A Storylight process
launched from inside the Claude desktop app's shell (any Claude Code session,
including subagents) inherits Claude's MSIX package identity, and Windows
silently redirects its `%APPDATA%`/`%LOCALAPPDATA%` file I/O into
`%LOCALAPPDATA%\Packages\Claude_*\LocalCache\{Roaming,Local}`. The paths look
identical in code and in the shell, but they are a **different universe** from
the one the user's own launches (Start menu, taskbar pin, Explorer) see: a
different catalog, different logs, different caches. Reads from the agent
shell (python, `ls`, `tail`) are redirected the same way, so the agent cannot
even *see* the user's real files at those paths. This cost us a confusing
"data loss" hunt on 2026-08-08 (two apps open side by side, one full, one
empty). To operate on the user's real AppData from an agent session, go
through an unpackaged intermediary — e.g. write a `.bat` and launch it with
`explorer.exe <path-to-bat>` — and use an unvirtualized directory (like the
user's home root) as the exchange mailbox.

## Terminology

**Library** is the place in the UI. **Catalog** is the technical term for the
data store (SPEC L-5.1's `.slcat` — built; see
[architecture/data.md](architecture/data.md)). Lightroom draws the same line,
and JW uses both words interchangeably in conversation, so the UI commits to
"Library" and only internals say "catalog".

The hierarchy is **library → collection → pile → image**:

| Level | What it is | Where it comes from |
|---|---|---|
| Collection | one imported shoot | a folder on disk + an import record |
| Pile | a run of visually similar frames | drafts from clustering; kept piles from naming / carving by hand |
| Image | one file | — |

A **draft pile** is the algorithm's suggestion — recomputed every scan, free to
reshuffle. A **kept pile** is a user decision — stored in the catalog by
filename, survives everything, always re-applied on top of fresh drafts. Naming
a draft promotes it to a kept pile. (Code and catalog scopes still say
`grouping` for compatibility.)

## Views

`ui/index.html` holds all four views (Home, Import, Library, Develop);
`main.js` owns Import + Develop plus shared helpers and the header (Tasks
button, logging), and `library.js` owns Library + Home and is loaded second so
it can use main.js's helpers.

### Home (`library.js`, `home_data` in `library_cmds.rs`)

The landing screen: one uniform-row grid of tiles sized to the window. In
priority order — an Import tile, recent **collections** (double-wide, a
crossfading slideshow cover with a strip of up to four per-scene nominee
thumbnails, keylined so they read on any cover), kept **piles** (the same
scattered-prints render as the catalog, via the shared `stackSheets`), and
recent **photos** (drawn as single filmstrip frames, 80% scale, growing to
100% on hover). Collections and piles are never dropped to fit — only recent
photos fill leftover space, and the page scrolls if the essentials overrun.
Hovering a stack scrubs between three of its frames, each shown at the angle
it holds in the pile. `home_data` refetches on every visit (cached layout
paints instantly first).

### Import (`crates/ingest`, `app/src-tauri/src/ingest_cmds.rs`)

Detects cards by looking for a `DCIM` folder on every drive letter. Groups their
media into **events** by capture-time gap — hour-scale by default, because an
event is a whole shoot, the thing you name and import once. (See SPEC L-5.9a:
this is deliberately *not* the minute-scale threshold used for culling scenes.
On a real card, 90 s gave 77 events where an hour gave 11.)

- Capture time comes from **file mtime**, not EXIF. On a camera-written card the
  mtime *is* the capture time and reading it is orders of magnitude faster than
  parsing EXIF for thousands of files.
- Import copies with a 1 MB streaming loop, **preserves mtime** (a plain copy
  stamps today's date on every file — this bit us once already), hashes the
  source as it streams, then re-reads the destination and compares blake3.
- A file already present at the right size is **not** assumed good: if
  verification is on, both sides are hashed before it counts. That flag gates
  deleting originals, so it must never over-claim.
- `delete_from_card` refuses unless a verified import of *exactly this content*
  exists and the destination folder is still there. Removable media has no
  Recycle Bin.
- **Storylight never writes to a source card.** All state lives app-side.

### Library (`crates/library`, `app/src-tauri/src/library_cmds.rs`)

Lists collections from the catalog, then clusters one into **draft piles**.

Opening a collection never blocks: the scan runs on the isolated index pool and
**streams partial results** — piles form, slide, and merge on screen while
fingerprinting continues (adaptively: a warm re-open renders once with no
intermediate flash), with a progress bar, a generation token so a departed
collection's late events can't repaint the current view, and a registered entry
in the Tasks button. Full design: [async.md](async.md).

Clustering is two passes, and the shape matters — the first attempt chained each
frame to its immediate predecessor and fragmented a 678-frame concert into 251
piles, because one twitchy frame severs a run permanently and a difference hash
on a dim stage is noisy enough for that to happen constantly.

1. Each frame gets a **signature**: a 64-bit difference hash (structure) plus a
   4×4 RGB grid (colour layout, which stays steady while the camera points at
   the same thing). Distance is `64 × (0.6·structure + 0.4·colour)`, kept on a
   0–64 scale so it reads in the same units as a plain Hamming threshold.
2. **Pass 1** grows runs, admitting a frame if it is close to the run's
   *centroid* or to the previous frame. Capture-time gap is a hard boundary.
3. **Pass 2** unions runs whose centroids look alike and that sit within four
   gaps of each other in time — this is what lets a grouping hold
   **non-consecutive** frames.

`examples/grouping_sweep.rs` reproduces the tuning sweep on a real folder. On
the oak-chorus concert: threshold 12 → 229 groupings, **22 → 78** (the default),
30 → 11.

Groupings render as piles of prints. Scatter angles are seeded from the grouping
key via xorshift so a pile looks **identical on every render** rather than
reshuffling as you scroll; the top sheet sits at exactly 0°.

Users can name a pile (naming a draft **promotes it to a kept pile**), drag one
stack onto another to gather them (a dragged member of a checkbox selection
brings the selection with it), and shift-click a frame to split there. All of it
persists in the catalog and is re-applied on rescan — splits before merges,
since a split can create the anchor a merge refers to.

**The loupe:** clicking a stack flies its frames out into a full-screen grid
(only on-screen frames animate; the rest lazy-load on scroll). A focus cursor
moves with the arrow keys (Up/Down by a grid row); **P picks, X rejects, U
clears** — acting on the multi-selection when there is one, else the focused
frame — with green ⚑ / red ✕ badges, dimmed rejects, and persistence to the
catalog + XMP. Bindings live in a `KEYMAP` table in `library.js`, ready to be
made user-configurable. Esc / Back / the crumb return to the collection;
double-click or Enter opens Develop. Frames drag into piles from here too.

### Develop (`crates/pipeline`, `ui/develop.js`)

The Phase 0 walking skeleton, now proven: a native Win32 child window inside the
Tauri window, rendered by wgpu on a DX12 swapchain, positioned from the web UI
via a `ResizeObserver`.

**Measured: 0.5 ms core render, 2.4 ms round-trip** against a 50 ms target.

Two traps worth knowing:

- WebView2 hosts its own child HWND covering the client area. Ours must be
  raised with `SetWindowPos(HWND_TOP)` on every move or the page paints over the
  GPU surface — the symptom is a viewport that stays background-coloured while
  every command reports success.
- EXIF orientation is applied **in the shader** by swizzling UVs, so rotation is
  free. The import grid can't do that (it makes real thumbnails) and rotates
  pixels instead.

The Basic panel runs the **per-pixel** half of Lightroom in pipeline order:
white balance, exposure, highlights/shadows/whites/blacks, contrast, a four-region
parametric tone curve, vibrance/saturation, vignette, grain. Params travel as six
vec4s in a 96-byte uniform. The panel (`ui/develop.js`) is data-driven with
collapsible sections and per-section / double-click-per-slider reset, and uses
plain language with the Lightroom term as a tooltip ("Effects" -> "Vignette &
grain"). Texture/Clarity/Dehaze and the Detail panel are shown but inert: they
need neighbour passes (blur/sharpen/denoise), so they are dimmed rather than
faked. Edits persist per photo: saved to the catalog on slider release
(debounced), applied before the first paint on reopen, and mirrored to the
photo's XMP sidecar ~2 s later.

Opening an image from a grouping keeps a back-link: `← grouping`, `‹ n of m ›`,
arrow keys to step, Esc to return.

## State on disk

| What | Where |
|---|---|
| Everything persistent (names, merges, splits, imports, flags, piles, recents, settings, develop edits) | `%APPDATA%\Storylight\catalog.slcat` (WAL SQLite; see docs/architecture/data.md) |
| Flags + develop edits, mirrored for interop/recovery | `IMG_1234.xmp` sidecars next to each raw |
| Thumbnail cache | `%LOCALAPPDATA%\Storylight\thumbs\<blake3>.jpg` |
| Sharpness scores | `%LOCALAPPDATA%\Storylight\sharpness\<hash>.txt` |
| Catalog backups / breadcrumb / label defaults | `catalog.slcat.bak1..3`, `library-root.txt`, `label-defaults.json` in `%APPDATA%\Storylight` |

Events are keyed by `volume serial | first filename | start epoch`, deliberately
excluding the file count so a name survives shooting more into the same event; a
separate content hash detects frames added since an import. Groupings are keyed
by `collection path | first filename`.

## Known gaps

- **The catalog is new and lightly travelled.** Migration from the JSON ledger,
  the corruption rebuild, and LR sidecar interop all work in tests and on this
  machine, but haven't seen real-world mileage. The LR-import interop test
  (rating/flag/develop values appearing in Lightroom Classic) hasn't been run
  against a real LR install yet. Color labels exist in schema only — no UI.
- **Demosaic is simple-quad, half-res only**: the WGSL compute pass landed
  (~950 ms CPU → a few ms GPU), but it is still a 2×2 quad collapse, not
  AMaZE/RCD-grade interpolation, and there is no full-res path for 1:1 zoom.
- Develop has the full per-pixel Basic panel; Texture/Clarity/Dehaze, the tone-
  curve *graph* (only the region sliders exist), HSL, and Detail (sharpen/
  denoise) still need neighbour passes.
- **Flags don't pay off yet**: picks/rejects exist and persist, but there is no
  filter (show picks / hide rejects), no auto-advance culling mode, and no
  export — the cull → deliver loop is open at the deliver end.
- Grouping's pass-2 merge only reaches ~8 minutes, so a subject revisited much
  later stays in separate piles. The descriptor is hand-rolled, not the CLIP
  embedding SPEC L-5.9b calls for.
- Thumbnail cache never evicts.
- No split for a *collection*, only for events and groupings.
- Quality is sharpness-only so far (a composite Issue model is in place; exposure/eyes/composition are future one-line additions). Absolute VoL thresholds want recalibration across more collections; sensor noise inflates VoL.
- New-collection MOVES originals (copy-verify-then-delete); tested for safety by the review workflow but not yet exercised on a real cross-volume move.
- Frame drag-to-stack "moves" via a union pile; built without live testing.
- Library state is in memory: reopening the app returns to the library root.
