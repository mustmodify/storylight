# slcli — Storylight command-line tools

Headless companion to the Storylight app (spec §E-11.6). It shares the `ingest` and `pipeline` crates with the app but is a
standalone tool: it does not open the Storylight catalog, and it does not use the `metrics` or `library` crates.

- **Binary:** `C:\Users\jw\storylight\target\debug\slcli.exe`
- **Source:** `crates/cli/src/main.rs`
- **Build:** through the build script under a build lease (CONTRIBUTING sections 0 to 2; `-j 2` is set in `.cargo/config.toml`), package `storylight-cli`; add `--release` for speed

Requires the Rust toolchain (`~/.cargo/bin` on PATH). No GPU needed — `slcli` is
pure CPU and does not touch the wgpu pipeline.

---

## `slcli sheets` — scene grouping + contact sheets

Groups a folder of photos into scenes by capture-time gaps and renders a labeled
contact sheet per scene, plus a JSON manifest. Built for AI-assisted review:
point an assistant at the sheets and it can cull, rank, and recommend edits.

```
slcli sheets <DIR> [OPTIONS]
```

| Option | Default | Meaning |
|---|---|---|
| `--out <DIR>` | `<DIR>\_contact-sheets` | Output directory |
| `--gap <SECONDS>` | `90` | A gap larger than this starts a new scene |
| `--cols <N>` | `3` | Grid columns |
| `--tile <PX>` | `800` | Each image is fitted inside a tile×tile box |
| `--per-sheet <N>` | `9` | Images per page; a bigger scene spans multiple pages |
| `--recurse` | off | Descend into subdirectories |
| `--lr-catalog <FILE.lrcat>` | none | Read Lightroom pick/reject flags and ratings |
| `--include-rejects` | off | Keep shots Lightroom marked as rejected (default: skipped) |
| `--collapse-brackets` | off | Render one tile per detected bracket instead of every frame |
| `--bracket-window <SECONDS>` | `2` | Frames this far apart can belong to the same bracket |
| `--bracket-span <STOPS>` | `1` | A bracket must span at least this much metered EV |
| `--shutter-rule <MULT>` | `1` | Multiplier on the 1/focal rule; `2` warns more, `0.5` less |

**Example — the workflow this was built for:**

```
slcli sheets "E:\Photography\2026\Camille 1" ^
  --lr-catalog "E:\__data__\lightroom-catalog-starting-august-2023\lightroom-catalog-starting-august-2023-v13-5.lrcat" ^
  --per-sheet 12 --cols 3 --tile 760
```

Output: `_contact-sheets\group-NN[-pM].jpg` + `manifest.json`, and a console
summary of flag counts and scene boundaries.

### What lands on each tile

Filename, capture time, exposure summary (shutter / aperture / ISO), and — when
`--lr-catalog` is given — a `PICK` or `REJECT` badge and star rating. Bracket
and shutter badges follow the exposure on the second line. The sheet header
carries the group number, date, and shot count.

### manifest.json

```json
[ { "group": 1,
    "start": "2026-04-21 16:38:48", "end": "2026-04-21 16:46:21",
    "files": [ { "name": "_T1A2372.CR3", "time": "...", "flag": "pick", "rating": null,
                 "bracket": { "id": 1, "role": "base", "index": 1, "size": 4 },
                 "slow_shutter_stops": 0.58 } ],
    "sheets": ["group-01-p1.jpg", "group-01-p2.jpg"] } ]
```

Sheets are `group-NN.jpg`, or `group-NN-pK.jpg` when a group spans more than
one page (`--per-sheet`).

`flag` is `"pick"` / `"reject"` / `"none"`, or `null` when no catalog was given
or the file is not in the catalog. `bracket` and `slow_shutter_stops` are
omitted entirely when they don't apply.

---

## Bracket detection

A bracket is a run of frames each within `--bracket-window` seconds of the
previous one, holding **at least two raws whose metered EV spans
`--bracket-span` stops or more**. The span test is the whole trick: frames fired
at fixed settings collapse to one EV no matter how fast they came, so a 12-frame
portrait burst never trips it while a 3-frame AEB set always does. Runs longer
than nine frames are rejected outright — no camera brackets deeper than that, so
a longer run is a burst that happened to drift in exposure.

Metered EV is referred to ISO 100 (`log2(N²/t) − log2(ISO/100)`), which matters
because Canon's auto-ISO brackets by varying ISO as often as shutter. A set that
looks like three different ISOs at one shutter speed is still ±3 EV.

Each frame in a set gets a role:

| Role | Meaning |
|---|---|
| `base` | The raw nearest the middle of the spread — the frame to merge from |
| `wing` | An over- or under-exposed raw |
| `hdr` | A **non-raw** sharing the set's timestamps: the camera's own HDR composite |

`--collapse-brackets` keeps only the `base` frame of each set. On a morning of
bracketed landscapes that is the difference between reviewing 164 tiles and
reviewing 41 — and it is raw-first on purpose: the base CR3 is the file you feed
to `Photo > Photo Merge > HDR`, not the JPEG the camera already flattened.

---

## Shutter-speed check

Every frame with both a shutter speed and a focal length is measured against the
reciprocal rule (1/focal), and the tile is badged when it falls short:

| Badge | Condition |
|---|---|
| `SLOW` (amber) | Slower than 1/focal |
| `SHAKE RISK` (red) | A full stop or more slower than 1/focal |

The manifest carries the exact figure as `slow_shutter_stops`. `--shutter-rule`
scales the line: `2.0` demands 1/(2·focal) and warns more often, `0.5` tolerates
1/(0.5·focal) and warns less.

**This is a camera-shake heuristic and nothing more.** It knows nothing about
stabilisation, so an IS lens will trip it and still be sharp; and — the more
dangerous direction — it knows nothing about *subject* movement, which needs a
faster shutter than 1/focal at any focal length. A standing person at 1/60 and
35mm passes this check and can still be soft. Focal length is used as recorded,
with no crop-factor correction.

---

## Lightroom flags: what is readable from where

**This is the non-obvious part.** Lightroom splits its metadata:

- **Ratings and color labels** go to XMP (sidecars or embedded) if "Automatically
  write changes into XMP" is on or you press Ctrl+S — readable from the files.
- **Pick/reject flags are never written to XMP by design.** They live only inside
  the `.lrcat`, which is a SQLite database. `slcli` reads them directly:
  `Adobe_images.pick` where `1` = flagged, `-1` = rejected, `0` = unflagged,
  joined through `AgLibraryFile` → `AgLibraryFolder` → `AgLibraryRootFolder` to
  reconstruct absolute paths.

The catalog is **copied to a temp file before opening** (along with any `-wal`),
so an open Lightroom session can't lock us out and we can't corrupt it. Reads
only — `slcli` never writes to the catalog.

JW's catalogs (as of 2026-08): `E:\__data__\lightroom-catalog-starting-august-2023\...-v13-5.lrcat`
is the current one; a 2022 catalog and an older 2023 catalog sit alongside it.

---

## Sizing sheets for AI review

Claude's vision input downscales **each uploaded image** to roughly 1.15 MP (~1568 px long
edge) regardless of what you send (Anthropic's vision guidance, as of 2026-11; not re-checked against a live client, and other
vision models and clients differ: check before relying on it). That sets the real per-tile resolution:

| Layout | Effective tile | Good for |
|---|---|---|
| 12-up | ~450 px | Composition, pose, obvious rejects |
| 9-up | ~520 px | Same, slightly better expression reading |
| 4–6-up | ~700–780 px | Expression detail, edit recommendations |
| Separate attachments | full 1.15 MP each | Critical sharpness ("are her eyes tack sharp") |

**Sending images as individual attachments always beats a contact sheet for
detail** — each one gets its own full budget. Sheets win on context, ordering,
and filename labeling. In practice: sheets to cull and rank, then 1:1 crops or
full attachments to confirm focus on the finalists.

---

## Implementation notes

- **Capture time:** raws go through rawler's metadata reader (kamadak-exif can't
  parse CR3's ISO-BMFF container); JPEG/TIFF go through kamadak-exif. Falls back
  to file mtime and prints a warning naming how many files fell back — if you see
  that warning for raws, grouping is running on file dates, not shot dates, and
  the scene boundaries are meaningless.
- **Tiles** use the camera's embedded JPEG preview when available (fast, and
  color-correct because it's the camera's own render), falling back to a full raw
  decode plus the half-res demosaic in `storylight-pipeline`.
- **EXIF orientation is applied manually** — neither rawler previews nor
  `image::open` rotate for you.
- Formats: CR2/CR3/NEF/NRW/ARW/SRF/SR2/RAF/ORF/RW2/DNG/PEF/SRW/3FR/IIQ plus
  JPEG/PNG/TIFF. Undecodable files draw a "(decode failed)" tile and log to stderr.
- Re-running is safe: the output directory is skipped during the file scan.

## Known limitations

- Grouping is **time-gap only** so far. Spec L-5.9b calls for CLIP-family visual
  embeddings + perceptual hashing on top, so scenes survive gaps and split
  back-to-back subjects. Not built yet.
- Bracket detection is exposure-only: it never compares pixels, so a bracket
  where the photographer recomposed between frames is still called a bracket.
- Two bracket sets fired less than `--bracket-window` apart merge into one set
  of six. Harmless for review, wrong in the manifest.
- No 1:1 face/eye crop pass yet — the single biggest gap for culling accuracy
  (see spec A-10.7). Contact sheets cannot support sharpness judgments.
- `sheets` is the only subcommand.

## Field notes (2026-08-08, "Camille 1", 584 frames)

First real run. 90 s gap produced 11 scenes that matched the actual shoot
structure well. 52 sheets at 12-up were enough to review every frame and argue
with 22 Lightroom picks — the review found two over-picked near-identical bursts,
five unflagged keepers (notably the shoot's only genuine smile and only laugh),
and ~55 blown frames from a flash-misfire run that had never been rejected.

Conclusion worth carrying forward: **this workflow already replaces something
Lightroom does badly, using ~400 lines and no GPU.** Consider pulling scene
grouping and the AI culling assistant earlier than their Phase 5/7 slots.

## Field notes (2026-08-08, "Sunrise with Lisbon", 426 frames)

The run that motivated brackets and the shutter check. 422 frames after
rejects, 6 scenes, 37 sheets at 12-up — and reviewing all of it surfaced two
things the sheets could have told us on page one.

**Brackets.** 47 sets covering 188 frames. The five landscape scenes were
*entirely* AEB: 3 CR3 + 1 in-camera HDR JPEG per tripod position, so 164 files
were 41 photographs. `--collapse-brackets` turns those five scenes from 26
sheets into 4. The detector got every set right, including picking the correct
base out of ±3 EV sets where the camera bracketed by ISO rather than shutter.

**Shutter.** 160 frames below the reciprocal rule, 70 of them by a stop or more.
Cause: aperture was left at f/18–f/20 after the sunrise landscapes and carried
into a dark forest, with auto-ISO pinned at 12800 and the shutter falling to
1/8–1/4 s. That is ~170 frames of a 258-frame portrait session, and it ran for
ten minutes before anyone noticed. The worst frame measures 5.1 stops slow.
A red badge on sheet 3 would have caught it in the field.

Both features are worth having in the app's culling UI, not just the CLI: the
bracket collapse is a view toggle and the shutter badge is a thumbnail overlay.
