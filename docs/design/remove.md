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
