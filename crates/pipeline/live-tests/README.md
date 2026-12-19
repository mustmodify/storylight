# live-tests — real blown-highlight raws for #127

The highlight-reconstruction fix (blown skies going grey/white instead of
magenta) is enforced two ways:

- **Synthetic** — `reconstruct_highlights` unit tests and the
  `gpu_reconstructs_a_blown_neutral` GPU test in `../src/lib.rs`. Always run.
- **Real raws** — `gpu_demosaic_parity_live_tests` (also in `../src/lib.rs`)
  decodes every raw dropped in **this** directory and checks the GPU shader
  matches the CPU path within `0.002 + |v|·0.0015` (value-scaled, since f16
  steps grow with the value) on genuinely clipped data. It is **`#[ignore]`d**
  (a fresh clone or a worktree has no raws here, so a plain run would have
  printed "ok" for a test that never ran, #349) and **fails when this dir is
  empty**. Run it deliberately:
  `cargo test -p storylight-pipeline --lib -- --ignored gpu_demosaic_parity_live_tests`
  (the other real-raw tests, `gpu_demosaic_matches_cpu_on_real_raw` and
  `gpu_matches_cpu_through_every_adobe_profile`, are ignored the same way and take
  `STORYLIGHT_TEST_RAW=<a raw>`).

The raws themselves are **git-ignored** (large + personal) — only this README and
`.gitignore` are tracked. To populate it, drop a few actually-blown Bayer raws
here (Canon CR3/CR2, etc.). DNG / float / non-Bayer are skipped.

Finding candidates automatically: the `find_blown` example ranks a whole tree by
clip% per channel (`neutral` = blown sky = the magenta case; `colour` = a
specular that should keep its hue):

```
# Git Bash
cargo run -p storylight-pipeline --example find_blown --release -- <root> | sort -k2 -rn

# PowerShell (no `sort -k`); rows are streamed unsorted, candidates start "HIT"
cargo run -p storylight-pipeline --example find_blown --release -- <root> |
  Select-String '^HIT' | Sort-Object { [double](-split $_.Line)[1] } -Descending
```

The spread this dir was seeded with (from `<overflow root>`): an R5 CR3 blown snow-sky, a
5D3 CR2 sunrise, a 40D CR2 sunrise (three cameras / two formats, all neutral
blown skies), plus a 5D3 CR2 with a warm coloured highlight that must keep its hue.

## Slider pictures

`slider_strips` (in `../src/tests/slider_strips.rs`, `#[ignore]`d) renders one
raw here (`_T1A8048.CR3`, the R5 frame, unless `STORYLIGHT_STRIP_RAW` names
another) through the display shader at each value of a slider, with the default
look on as a raw gets it, and writes a PNG per value plus a contact strip with
the value printed above each tile, and `stats.txt` (mean, 5th and 95th
percentile of the displayed brightness, 0-255). It is for judging how strong a
slider should be from pictures; it checks nothing about them, and fails if the
raw or a GPU is missing. The raws are git-ignored and live only in the main
checkout, so a run from a worktree needs `STORYLIGHT_STRIP_RAW` pointing at one
(it is only read):

```
# Git Bash
STORYLIGHT_STRIP_RAW=<raw> STORYLIGHT_STRIP_LABEL=before cargo test -p storylight-pipeline slider_strips -- --ignored --nocapture

# PowerShell
$env:STORYLIGHT_STRIP_RAW='<raw>'; $env:STORYLIGHT_STRIP_LABEL='before'; cargo test -p storylight-pipeline slider_strips -- --ignored --nocapture
```

The pictures go to `target/slider-strips/<slider>/<label>/` (`STORYLIGHT_STRIP_DIR`
names another folder). Run it before and after a change with two labels. The
module comment lists the other variables and what the pictures leave out (no
sharpening, noise reduction or full-resolution window). The picture has its
whole mip chain, so Texture, Clarity, Dehaze's local share and Encrisp show;
`STORYLIGHT_STRIP_WIDTH` and `STORYLIGHT_STRIP_SHOWN` draw a larger source
smaller, as at fit view (a 4096 px source drawn 1366 px wide is an R5 raw in a
1400 px easel).
