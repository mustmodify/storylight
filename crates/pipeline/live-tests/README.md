# live-tests — real blown-highlight raws for #127

The highlight-reconstruction fix (blown skies going grey/white instead of
magenta) is enforced two ways:

- **Synthetic** — `reconstruct_highlights` unit tests and the
  `gpu_reconstructs_a_blown_neutral` GPU test in `../src/lib.rs`. Always run.
- **Real raws** — `gpu_demosaic_parity_live_tests` (also in `../src/lib.rs`)
  decodes every raw dropped in **this** directory and checks the GPU shader
  matches the CPU path to 0.002 on genuinely clipped data. It **skips cleanly
  when this dir is empty**, so fresh clones and CI never need the files.

The raws themselves are **git-ignored** (large + personal) — only this README and
`.gitignore` are tracked. To populate it, drop a few actually-blown Bayer raws
here (Canon CR3/CR2, etc.). DNG / float / non-Bayer are skipped.

Finding candidates automatically: the `find_blown` example ranks a whole tree by
clip% per channel (`neutral` = blown sky = the magenta case; `colour` = a
specular that should keep its hue):

```
cargo run -p storylight-pipeline --example find_blown --release -- <root> | sort -k2 -rn
```

The spread this dir was seeded with (from `M:\media`): an R5 CR3 blown snow-sky, a
5D3 CR2 sunrise, a 40D CR2 sunrise (three cameras / two formats, all neutral
blown skies), plus a 5D3 CR2 with a warm coloured highlight that must keep its hue.
