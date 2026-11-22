# Remove (#913): the spots of a photo

**What it is.** Remove fills a spot (dust, a blemish, a stray object) from what is around it, with a model (LaMa, the `remove` model).
A spot is a circle or a brush stroke. It is its own list in the edit, `removals`, beside the masks and not a mask kind (Tech Lead
ruling, 2026-11-21): a spot is a fill placed BEFORE tone and colour, not a selection that carries sliders.

**Slices.** 1 the model in the registry; 2 the fill engine (`crates/vision/src/removals.rs`); 3a the spot list in the edit and
`develop.remove.run` (this slice, no pixels yet); 3b the fills (off the render thread, cached per edit, applied before tone,
export with the same fills); 3c the screen.

**Storage (3a).** `DevelopEdit.removals` is a JSON list of `Spot::to_json` objects, kept to six decimals: positions are fractions of
the picture's own edges (x of the width, y of the height), a radius or brush size a fraction of the long edge, so a crop or a
rotation does not move them. A JSON field with a default: no schema number, and an edit or sidecar without the key reads as no
spots. At most 64 spots, 512 points a stroke. One `develop.remove.run` call is one step in the library history. In 3a, copy and paste leave the list
out (it is in no paste group yet); vibes never carry it (a vibe is a look).

**Paste (Tech Lead ruling, 2026-11-21; built in 3c with the UI).** A "Remove" paste group, OFF by default like Masks, shown in Copy
settings with its count ("Remove (3 spots)"): sensor dust sits in the same place on every frame of a shoot, and copying the spots
across a series is the reason to sync them. It carries positions and sizes in per-edge proportions of the upright, uncropped photo, so
a different crop or size does not matter; the fill is recomputed on the target from its own pixels and never copied. A target in a
different orientation (portrait onto landscape) gets no spots, with a note that they were skipped: the dust is on the sensor.

**Lightroom.** Spots are stored in our sidecar only (`storylight:Params`). They are NOT written as Lightroom RetouchAreas,
because Lightroom cannot redo our fill; in Lightroom the spots are simply absent.

**Grain (3b, Tech Lead ruling).** The grain over a fill is matched to the photo's own noise with `crates/pipeline/src/noise.rs`
(the per-photo `NoiseTable`, per brightness band, measured once before any slider): the band of the fill's own brightness,
scaled with `NoiseTable::at_site` to the size drawn (fit, 100% window, export), seeded per spot id and position so it does not
shimmer. A test: the noise inside a filled spot at 100% is within tolerance of the table's value for its band. No table: no grain,
logged once, the fill is not blocked.

## How the fill is made and drawn (3b)

- **Once per spot, at the working image's resolution.** A job (`app/src-tauri/src/fills_job.rs`) runs when the open photo's list changes or a photo opens with a list. For each spot it asks the render thread for the model window as the working image is developed, BEFORE any fill and before any Develop slider (`Msg::Crop`), runs the removal model (one session for the app), and sends the finished patches back (`Msg::Fills`). The picture shows unfilled until they arrive. Every slider then applies to the fill as it applies to the picture; at 100 % and in export the same patch is drawn at that scale (3b-3 for export).
- **Where it is drawn.** `Viewport::set_fills` writes the patches into mip 0 of the working image over a saved copy of what was there, then rebuilds the mips and the base plane (measured 1.4 to 3.8 ms a change at 24 and 45 MP). An empty list puts every pixel back exactly. A crop for the model puts the saved originals back over its copy, so a second spot never sees the first spot's fill by accident (the Remover applies earlier fills itself, deliberately).
- **Grain.** The fill is smooth where the photo has noise, so each patch gets grain matched to the photo's own noise table (`crates/pipeline/src/noise.rs`), seeded from the photo and the spot's own bytes: a moved spot gets new grain, an unchanged spot keeps its grain whatever happens to the others. No table (a photo whose noise could not be measured): no grain, and the fill is still drawn. With #933's denoised base in use the fill comes from that base and gets no table grain: whichever of #913 and #933 lands second carries that, with one test.
- **Cache.** Fills are kept on disk between sessions (`fills` inside #933's deep-denoise cache folder, one file a fill, 512 MB, oldest first; the sweep removes only files named like the cache's own). The key of a fill hashes the model's version, the spot, the window, the source pixels and the earlier fills, so a changed photo or a different model is a miss, never a stale fill. A list that grew by one spot runs the model once.
- **The weak cases.**
  - *Highlights.* The working image is not clamped, the model takes 8 bits. A window with values above 1.0 is divided by its largest value before the sRGB encode and multiplied back after, so a bright window keeps its shape. A spot inside a CLIPPED area (a dust spot on a blown sky) is filled from the flat plateau around it: the fill is as flat as the clipped area, not a recovery of detail that is not there.
  - *A big object.* The window is a square around the spot, cut at the photo's scale up to 512 px and shrunk to fit above that: a spot much larger than a fifth of the picture is filled at lower detail.
  - *The photo is not open.* The list is stored whether or not the photo is open, but the fill is made and drawn only for the photo open in Develop.

