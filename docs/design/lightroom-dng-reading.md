# Reading Lightroom's merged DNGs (`*-HDR.dng`)

**Status:** research note, 2026-09-05, ready for a builder. Nothing here is built.
Written from a read-only investigation; the temporary probe programs it used are
deleted. Owner: JW.

## The question

Storylight cannot open the DNGs Lightroom Classic writes when it merges an HDR
(for example `_T1A5937-HDR.dng`). They show as undecodable tiles. Why, and what
is the cheapest honest way to make them readable?

JW's rule (2026-09-05): if Storylight cannot read them it should pretend they do
not exist. The bracket code already follows that (`is_unreadable_output` in
`crates/library/src/brackets.rs`, on branch `wt/hdr`). This note says what
"reading them" would take, so the rule can be relaxed in steps.

## What the files are

Parsed two real files with a small TIFF dumper: `_T1A5937-HDR.dng` (Lightroom
Classic 15.5, 21 MB, 2026) and `BH1A2122-HDR.dng` (Lightroom Classic 14.3, 67 MB,
2025). Same structure in both:

| Part | Detail |
|---|---|
| Version | DNG 1.7.0.0, Canon EOS R5 |
| Full image (SubIFD 0) | 8192x5464, **3 channels, 16-bit IEEE float, tiled**, Photometric `34892` (LinearRaw: already demosaiced), Compression **`52546` = JPEG XL**, JXL distance 0.5 (lossy) |
| Previews | SubIFD 2: 1024x683 8-bit RGB, JXL. SubIFD 3 and 5: 2048x1366 and 512x342 float, JXL. Also transparency masks (NewSubfileType 4/5) |
| IFD0 thumbnail | **256x171 baseline JPEG** (Compression 7), NewSubfileType 1 (reduced) |
| EXIF | Present and normal in IFD0's EXIF IFD (ISO, shutter, aperture, DateTimeOriginal, lens) |

So every Lightroom HDR merge since at least Classic 14 is a float, JPEG XL,
already-demosaiced file. It is not a Bayer raw.

## Why `rawler` 0.6.0 fails (reproduced)

Called `rawler` 0.6.0 directly on both files. `get_decoder` and
`analyze::extract_thumbnail_pixels` succeed. These fail:

| Call | Result | Where |
|---|---|---|
| `raw_metadata` | **panic** `index out of bounds: the len is 0 but the index is 0` | `rawler-0.6.0/src/decoders/dng.rs:170`, `get_raw_ifd` |
| `raw_image` (dummy or full) | same panic | same function |
| `full_image` | **panic** `Result::unwrap() on Err ... first two bytes are not an SOI marker` | `dng.rs:146` |

1. `get_raw_ifd` keeps only IFDs with compression 1, 7 or `0x884c` that are not
   reduced-size copies, then does `ifds[0]` with no length check. JPEG XL
   (`52546`) is not on the list, so the list is empty and indexing it panics.
2. Even without the panic it could not decode the pixels: `raw_image` handles
   only compression 1 and 7, and has no float or JPEG XL path.
3. `full_image` treats any preview that is not compression 1 as a JPEG and
   unwraps the decode; the preview is JPEG XL.

## What the repo gets wrong about it

Several comments say the panic is in "thumbnail extraction" (README.md around
line 321, ARCHITECTURE.md around line 192, the doc comments on `thumbnail_jpeg`
and `install_panic_filter` in `crates/ingest/src/lib.rs`). That is not where it
happens. **Thumbnail extraction works on these files.** The failure is the
step after it: `thumbnail_jpeg_from_rgb` calls `orientation_of`
(`crates/ingest/src/lib.rs`, around line 563), which asks the decoder for
`raw_metadata` just to read the orientation, and that is the call that panics.
Confirmed by running the app's own `thumb_sweep` example on copies of both
files: both reported `thumbnail decode panicked`.

The same `raw_metadata` call also sits behind `capture.rs::raw_metadata`
(used by `read_exif` and `read_shot_info`), so these files never get EXIF in the
catalog and the index pass leaves them untagged.

## Recommended fix, in tiers

Do tier 1 first. It is small and independent.

### Tier 1: thumbnails and EXIF (small; recommended now)

- In `orientation_of` (and any other raw-extension caller that only wants
  orientation), do not let a decoder panic fail the thumbnail. Catch the unwind
  (the repo already uses `catch_unwind` plus `PanicQuiet` for this) and fall back
  to reading IFD0's Orientation with `kamadak-exif`, which `ingest` already depends
  on and already uses for non-raw files. For these DNGs IFD0 says orientation 1.
  Keep rawler first for CR3 and other real raws: `kamadak-exif` does not read
  Canon CR3's EXIF.
- Optionally the same fallback in `capture.rs::raw_metadata`/`read_exif`, so a
  DNG's capture time, ISO, shutter and aperture reach the catalog. That makes
  these files appear in `library_brackets` data with real times.
- Result: the files show a 256x171 thumbnail (upscaled in the grid) and have
  EXIF. They remain read-only, not editable.
- Check: a unit test over a small synthetic DNG-like TIFF (IFD0 with a baseline
  JPEG thumbnail, a SubIFD with Compression 52546) asserting `thumbnail_jpeg`
  returns Ok with no panic. Real files are 21 to 67 MB and should not be
  committed; an `#[ignore]` test reading a path from an environment variable is
  fine for the real ones.
- Update the misleading comments listed above.

### Tier 2: proper previews (moderate)

Decode the embedded 1024x683 8-bit RGB JPEG XL preview (SubIFD 2, a single strip)
with `jxl-oxide` (pure Rust, MIT/Apache; version 0.12.6 as of 2026-05). Use it for
the loupe or a larger thumbnail. Notes:

- `jxl-oxide` rescales samples to the full range of the output type, which
  matters only for the float previews; the 8-bit RGB preview is the easy one.
- `rawler` 0.8.0 has a JPEG XL decompressor (`decompressors/jpegxl.rs`) built on
  `jxl-oxide`, useful as a reference. `rawler` is LGPL-2.1: read it, do not
  copy code from it without a licence decision.

### Tier 3: full pixels for Develop or an HDR merge input (large; do not start)

Needs a float JPEG XL tile decode and a develop path that takes already-demosaiced
linear data (no demosaic pass, apply DNG colour matrices and the profile). Upgrading
`rawler` to 0.8.0 (released 2026-08-08) does not solve this: from reading its
source, JPEG XL is supported only for 16-bit **integer** samples, so these float
files would return an error rather than a panic. Upgrading is a separate project
(its API appears to have changed: it takes a `RawSource` where this repo uses
`RawFile`) and should be justified by something other than these files. A merge
input should be the camera raws, not a previous merge.

## What a builder should not do

- Do not upgrade `rawler` just for this note.
- Do not make bracket detection depend on these files; they are results, never
  merge inputs. They are only relevant to bracket grouping because they sit beside
  the raws and, today, are hidden.
- Once tier 1 lands, revisit `is_unreadable_output` in `brackets.rs`: JW's rule
  was "ignore them unless Storylight can read them", and after tier 1 it can read
  them well enough to show. That is JW's call, not the builder's; ask.

## Suggested todo

> **Make Lightroom's merged DNGs not panic the thumbnail path (tier 1).**
> `orientation_of` in `crates/ingest/src/lib.rs` panics inside rawler 0.6.0
> (`dng.rs:170`) on JPEG XL, float, DNG 1.7 files from Lightroom Classic 14 and
> later. Catch it and fall back to `kamadak-exif` for orientation (and optionally
> EXIF in `capture.rs`). Fix the comments that blame the thumbnail extractor.
> Acceptance: `thumbnail_jpeg` returns a thumbnail for `_T1A5937-HDR.dng`; a
> synthetic-DNG unit test; no change to CR3 behaviour. Details in
> `docs/design/lightroom-dng-reading.md`.

## Not verified

- I did not run `rawler` 0.8.0; its behaviour is from reading its source.
- I did not test the `kamadak-exif` fallback on these files, so tier 1 is a
  recommendation, not a proven fix. The main directory's orientation value is from
  the TIFF dump.
- I did not trace every caller of `raw_metadata`, only `orientation_of` and
  `capture.rs`.
