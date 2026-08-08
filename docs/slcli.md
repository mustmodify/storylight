# slcli — Storylight command-line tools

Headless companion to the Storylight app (spec §E-11.6). Shares the same Rust
core crates, so anything it does the app can do later, and vice versa.

- **Binary:** `C:\Users\jw\storylight\target\debug\slcli.exe`
- **Source:** `crates/cli/src/main.rs`
- **Build:** `cargo build -p storylight-cli` (from the repo root; add `--release` for speed)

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
`--lr-catalog` is given — a `PICK` or `REJECT` badge and star rating. The sheet
header carries the group number, date, and shot count.

### manifest.json

```json
[ { "group": 1,
    "start": "2026-04-21 16:38:48", "end": "2026-04-21 16:46:21",
    "files": [ { "name": "_T1A2372.CR3", "time": "...", "flag": "pick", "rating": null } ],
    "sheets": ["group-02-p1.jpg"] } ]
```

`flag` is `"pick"` / `"reject"` / `"none"`, or `null` when no catalog was given
or the file is not in the catalog.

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

Vision models downscale **each uploaded image** to roughly 1.15 MP (~1568 px long
edge) regardless of what you send. That sets the real per-tile resolution:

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

- Grouping is **time-gap only** so far. Spec L-5.9 calls for CLIP-family visual
  embeddings + perceptual hashing on top, so scenes survive gaps and split
  back-to-back subjects. Not built yet.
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
