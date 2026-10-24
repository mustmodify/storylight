---
name: storylight-photo-album
description: Build a shareable single-page photo album website from a shoot in the user's Storylight catalog and publish it free on GitHub Pages. Use when the user wants to make an album, gallery or website of their photos, or to share a set of picks as a web page. The images come out of Storylight's own tools (cull, rank, render) - never a hand-rolled extractor.
---

# Photo album from Storylight

A static site: one `index.html`, an `images/` folder, a `README.md`. No build
step, no framework. Published on GitHub Pages.

Installed by Storylight's "Set up Storylight for Claude Code" button; it is
overwritten on the next setup, so don't edit it here. (For Storylight developers: its source is
`skills/storylight-photo-album/SKILL.md` in the Storylight repo.)

## 1. The images come from Storylight. Only from Storylight.

Storylight IS the image pipeline. Do not decode raws, extract embedded JPEGs,
fix orientation or build montages yourself (no Pillow, no ImageMagick, no
exiftool) - `frame_render` and `sheet_get` exist so you never touch raw decode
or orientation by hand. `frame_render` gives you each frame developed, with the
user's Develop edits and crop applied (see Render); `sheet_get` is the quick
preview. The `storylight` skill
describes every tool.

- **Not catalogued yet?** Import it into Storylight first - that is what it is
  for. There is no MCP import tool: ask the user to add the folder (Library ->
  "+ Add collection", or Import from a card) and open it once, so the
  grouping, EXIF and analysis passes run. Then `collection_list`.
- **Storylight not running?** Every tool says so. Ask the user to open it. Nobody to ask? Stop and report; never launch, kill or
  restart Storylight yourself (see the `storylight` skill).

Workflow:

1. `collection_list` -> the `collection_id`.
2. **Look over the shoot** without opening files: `sheet_get` with `collection_id` and a
   `stride` (every Nth frame) - or `sheet_list` then `sheet_get` per
   `stack_id` to see the shoot stack by stack. `frame_list` enumerates
   filenames, flags and tags cheaply; `flag:"pick"` shows what the user already
   chose.
3. **Cull.** One frame per burst: `stack_rank_get` orders a stack best-first and
   marks a winner. `frame_metrics_get` checks a specific frame before you keep
   it. Respect the user's own picks and rejects over your ranking.
4. **Confirm the selection** with the user (show it as a `sheet_get` of the
   chosen `filenames`). Don't flag frames in their catalog (`photo_flag_set`)
   unless they ask.
5. **Render**: `frame_render` with the chosen `filenames` (or `flag:"pick"`,
   plus `exclude`, to render every pick without typing the list), `out_dir` = the
   album's `images/` folder as an ABSOLUTE path (a relative one is refused),
   the sizes and size budget from section 1b, and - after
   checking the spread with `frame_metrics_get` - a `min_score` so a weak
   frame cannot slip into the album unnoticed. It holds back a frame whose
   weakest issue is below the bar: soft, blown highlights, light on the main
   person or face, a soft face, closed eyes (every frame counts as alone in its
   burst, so a brief blink counts). **Read the histogram first:**
   the sharpness score is calibrated on detailed subjects, and fog, haze, sky
   and other low-texture scenes read as "soft" (a hazy sunset shoot graded
   7 of 8 frames F); stage light can read as blown or as bad face light. If most
   of a good-looking set grades D/F, the score is
   misreading the scene - read the reasons it prints, skip `min_score` and look at the frames yourself
   (`sheet_get` with their filenames). Otherwise ~2.0 (a C) is a sensible bar. It reports
   what it skipped and why; tell the user rather than silently dropping a frame
   they asked for. A frame whose source is smaller than `long_edge` is never
   enlarged: it is written at its own size and the reply names it with that
   size, so say so to the user rather than presenting it as 2048 px.

   **`frame_render` renders each frame developed**: the user's Develop edits
   (exposure, white balance, noise reduction, their own rotation or
   straightening) and their crop are applied, as they see the photo in Develop,
   and a photo with no edits gets Develop's default look. An album of edited
   picks shows them as edited. `history_list` with `collection_id` and `filename`
   gives one named photo's Develop history (its slider and crop gestures). An export
   that applies the edits is not built yet.

**Groupings.** Storylight's stacks are real sub-scenes of the shoot. They are a
natural source of album sections (one section per stack, or "the best of each
stack"). A suggestion, not a rule - decide with the user.

## 1b. Size budget - decide it before 400 files exist

A page of full-quality renders does not fit on GitHub Pages: `frame_render`
writes JPEG quality 100 unless told otherwise, 1-2.5 MB a frame at 1600 px, so
400 picks are over 1 GB and every one had to be re-encoded by hand. Choose the
render settings first:

- **About 300-500 KB per image** at 1600-2048 px is plenty for a web album.
  Pass `max_kb: 400` (it finds the highest quality that fits, never below 60,
  and reports the quality used) or `quality: 82`.
- **The ceilings:** a GitHub Pages site is 1 GB at most, and one file 100 MB.
  Work out `frames x sizes x ~400 KB` before rendering: 400 frames x (1600 +
  480 px) is roughly 200 MB. If it is not comfortably under 1 GB, render fewer
  frames or a smaller `long_edges`.
- **Grid and lightbox from one render:** `long_edges: [1600, 480]` writes
  `<name>-1600.jpg` (lightbox) and `<name>-480.jpg` (grid thumbnail) from one
  develop of each frame.
- **Pixel sizes** for the `width`/`height` attributes are in `manifest.json` in
  `out_dir` (above 20 frames the reply itself is only a summary).
- **Shoot order:** `frame_list` with `sort:"time"`; filename order breaks when
  the camera's counter wraps.

A small album (up to about 50 frames) is then one call:
`frame_render {collection_id, flag:"pick", exclude:[...], long_edges:[1600,480], max_kb:400, out_dir:"<abs>/images"}`.
**A big one is rendered in chunks of about 50 frames per call** (list the picks
with `frame_list` `flag:"pick"` `sort:"time"`, then pass `filenames` in slices
of 50 with the same `out_dir`): one 400-frame call can hit the client's timeout
and holds up every other tool. `manifest.json` keeps growing across the calls.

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
- [ ] Repo size sensible: the site under 1 GB (GitHub Pages) and every file
      under 100 MB; 40-50 photos at 2048 px and `max_kb` 400 are about 20 MB.
- [ ] The user knows it will be **public and indexable** - a conscious choice for
      photos of identifiable people. Nothing private in the repo.

## 4. Publish on GitHub Pages

Creating a repository and pushing are outward-facing: confirm with the user
first, and use their git setup.

**Check what is available before promising anything:** run `gh --version` and
`gh auth status` up front. The GitHub CLI is not on every machine.

- **With `gh`:** steps 1-4 below as written.
- **Without `gh`** (the user's machine may lack it): `git` with Git Credential
  Manager still works, because a stored GitHub login usually exists
  (`git credential-manager github list`, or a push that does not ask for a
  password). Then:
  - Create the repo with the GitHub REST API, authenticating with the token the
    credential manager already holds (`printf "protocol=https\nhost=github.com\n\n" | git credential fill`
    prints it; use it in an `Authorization` header, never write it to a file or
    the chat): `POST https://api.github.com/user/repos` with
    `{"name": "<repo>", "private": false}`.
  - `git remote add origin https://github.com/<user>/<repo>.git`, then
    `git push -u origin main`.
  - Enable Pages with `POST https://api.github.com/repos/<user>/<repo>/pages`
    and `{"source": {"branch": "main", "path": "/"}}`.
  - If there is no stored login, ask the user to create the empty repo in the
    browser and enable Pages themselves (steps 1 and 3), then push.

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
