---
name: storylight-photo-album
description: Build a shareable single-page photo album website from a shoot in the user's Storylight catalog and publish it free on GitHub Pages. Use when the user wants to make an album, gallery or website of their photos, or to share a set of picks as a web page. The images come out of Storylight's own tools (cull, rank, render) - never a hand-rolled extractor.
---

# Photo album from Storylight

A static site: one `index.html`, an `images/` folder, a `README.md`. No build
step, no framework. Published on GitHub Pages.

Installed by Storylight's "Set up Storylight for Claude Code" button; it is
overwritten on the next setup, so don't edit it here - edit
`skills/storylight-photo-album/SKILL.md` in the Storylight repo.

## 1. The images come from Storylight. Only from Storylight.

Storylight IS the image pipeline. Do not decode raws, extract embedded JPEGs,
fix orientation or build montages yourself (no Pillow, no ImageMagick, no
exiftool) - `frame_render` and `sheet_get` exist so you never touch raw decode
or orientation by hand. What they give you is the camera's own rendition of each
frame, not the user's Develop edits (see Render). The `storylight` skill
describes every tool.

- **Not catalogued yet?** Import it into Storylight first - that is what it is
  for. There is no MCP import tool: ask the user to add the folder (Library ->
  "+ Add collection", or Import from a card) and open it once, so the
  grouping, EXIF and analysis passes run. Then `collection_list`.
- **Storylight not running?** Every tool says so. Ask the user to open it.

Workflow:

1. `collection_list` -> the `collection_id`.
2. **Look over the shoot** without opening files: `sheet_get` with `collection_id` and a
   `stride` (every Nth frame) - or `sheet_list` then `sheet_get` per
   `stack_id` to see the shoot pile by pile. `frame_list` enumerates
   filenames, flags and tags cheaply; `flag:"pick"` shows what the user already
   chose.
3. **Cull.** One frame per burst: `stack_rank_get` orders a pile best-first and
   marks a winner. `frame_metrics_get` checks a specific frame before you keep
   it. Respect the user's own picks and rejects over your ranking.
4. **Confirm the selection** with the user (show it as a `sheet_get` of the
   chosen `filenames`). Don't flag frames in their catalog (`photo_flag_set`)
   unless they ask.
5. **Render**: `frame_render` with the chosen `filenames`, `out_dir` = the
   album's `images/` folder as an ABSOLUTE path (a relative one is refused), `long_edge` 2048 (the default), and - after
   checking the spread with `frame_metrics_get` - a `min_score` so a soft
   frame cannot slip into the album unnoticed. **Read the histogram first:**
   the sharpness score is calibrated on detailed subjects, and fog, haze, sky
   and other low-texture scenes read as "soft" (a hazy sunset shoot graded
   7 of 8 frames F). If most of a good-looking set grades D/F, the score is
   misreading the scene - skip `min_score` and look at the frames yourself
   (`sheet_get` with their filenames). Otherwise ~2.0 (a C) is a sensible bar. It reports
   what it skipped and why; tell the user rather than silently dropping a frame
   they asked for. A frame whose source is smaller than `long_edge` is never
   enlarged: it is written at its own size and the reply names it with that
   size, so say so to the user rather than presenting it as 2048 px.

   **`frame_render` exports the camera's own rendition** of each frame (the
   preview JPEG embedded in the raw file, or the file itself for a JPEG, PNG or
   TIFF). It **ignores the user's Develop edits** (for example exposure, white
   balance, noise reduction, their own rotation or straightening) **and their
   crop**. The reply tells you which frames that affects: when a frame it wrote
   has a Develop edit stored (a slider, crop, straighten, flip or rotation off
   its default), the reply ends with "N of these M frames have Develop edits
   that were not applied: <names>", and says nothing when none do. If you see
   that line, tell the user which ones and that they were exported unedited and
   uncropped, and let them decide before anything is published. The line reads
   each photo's edit as it is now, so a photo whose edits were all undone or
   reset is not named. `history_list` with `collection_id` and `filename` gives
   one named photo's Develop history (its slider and crop gestures). An export
   that applies the edits is not built yet.

**Groupings.** Storylight's piles are real sub-scenes of the shoot. They are a
natural source of album sections (one section per pile, or "the best of each
pile"). A suggestion, not a rule - decide with the user.

## 2. The page

Start from a truly empty body. There is no house template and no seeded layout
on purpose: every album should be different and fitted to *these* photos and
*this* occasion. You already know heroes, masonry, grids, captions,
lightboxes - choose, don't default.

```html
<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title></title>
  <style>[hidden]{display:none!important}</style>
</head>
<body></body>
</html>
```

- **Content is static HTML** - every `<img>`, caption and heading in the markup,
  not injected by JavaScript. It then renders with JS off, in link-preview
  crawlers and in screenshots. JS is only for extras (a lightbox that reads the
  gallery from the DOM, ambient motion).
- Reference images as `images/<file>.jpg`, with `width`/`height` attributes and
  `loading="lazy"` below the fold.

## 3. Pre-flight checklist - each of these has cost a cycle before

- [ ] `[hidden]{display:none!important}` is present if anything uses `hidden`
      (any `display:` rule otherwise overrides it - this once left a full-screen
      overlay covering the page).
- [ ] **Single-weight display fonts** (Monoton and the like) have
      `font-weight:normal; font-synthesis:none` - headings are bold by default
      and the browser fakes bold by thickening strokes, differently per machine.
- [ ] Thin or outlined lettering over a photo has a soft dark backing behind it,
      and no blurred `text-shadow` (blur fills the gaps; use a hard offset).
- [ ] Web fonts load from a CDN with a fallback stack that still looks fine.
- [ ] **`og:image` is an absolute URL**
      (`https://<user>.github.io/<repo>/images/og-card.jpg`); plus `og:title`,
      `og:description`, `og:url`, `og:image:width`/`height`, `twitter:card` =
      `summary_large_image`, `twitter:image`, `theme-color`. Make a dedicated
      1200x630 card.
- [ ] No horizontal scroll on a phone; wide things scroll in their own box.
- [ ] Every image URL returns 200 (lazy images below the fold report
      "incomplete" until scrolled to - that isn't broken).
- [ ] Checked at standard DPI / on a second device - a high-DPI screen hides
      font and sharpness problems.
- [ ] Repo size sensible (a 40-50 photo album at 2048 px is well under 15 MB).
- [ ] The user knows it will be **public and indexable** - a conscious choice for
      photos of identifiable people. Nothing private in the repo.

## 4. Publish on GitHub Pages

Creating a repository and pushing are outward-facing: confirm with the user
first, and use their `gh`/git setup.

1. Create an **empty** repo (no README/licence, so the first push is clean).
2. Push `index.html`, `images/`, `README.md` to `main`.
3. Settings -> Pages -> Source: *Deploy from a branch*, `main`, `/ (root)`
   (or `gh api -X POST repos/<user>/<repo>/pages -f source[branch]=main -f source[path]=/`).
4. Live at `https://<user>.github.io/<repo>/` in a minute or two.

## 5. Caching - why "the fix didn't work"

- Pages + CDN take 1-2 minutes to rebuild. Verify with a cache-buster
  (`?v=<timestamp>`), not the first look.
- Browsers cache HTML/CSS: tell the user to **hard-refresh** (Ctrl+Shift+R).
- Chat apps cache link previews per URL for hours: share `?v=2`, or re-scrape
  in a preview debugger.

The long-form guide, with the reasoning behind each trap:
`docs/guides/creating-html-photo-albums-hosted-on-github.md` in the Storylight
repo.
