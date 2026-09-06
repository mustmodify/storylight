# Creating HTML photo albums hosted on GitHub Pages

A field guide for building a shareable, single-page photo album as a static
website and publishing it free on GitHub Pages. Distilled from actually building
one (a concert album) end to end — it records the traps that cost real time so the
next one is fast.

This is **peripheral to Storylight's core** — it's the "deliver a set of picks to
people" end of the workflow, not the editor. **Storylight is the image pipeline**
for it (TODO #159): the photos are surveyed, culled and exported with its MCP
tools, never with a hand-rolled extractor. For a Claude doing the work, the
installed `storylight-photo-album` skill (source: `skills/storylight-photo-album/`)
is the working version of this guide; this file keeps the reasoning.

## The shape

One `index.html` at the repo root, an `images/` folder of web-sized JPEGs, and a
README. No build step, no framework, no bundler. GitHub Pages serves the folder as
a website. That's the whole thing — everything below is how to make it good.

```
index.html      the page: structure, style, and the photo list
images/         the photographs (web-sized JPEGs) + a social-preview card
README.md
```

## 1. Getting the photos: Storylight, not a script

The first album pulled embedded JPEG previews out of raws with Python + Pillow
and fixed orientation by hand — and that is exactly the work Storylight's tools
exist to remove. Every trap it hit is handled once, inside the app: the embedded
preview usually carries **no** rotation tag (on a CR3 the orientation lives in
the container's own EXIF), so a naive extractor ships every portrait sideways;
phone JPEGs rotate differently again. Don't rediscover this. If the photos
aren't in Storylight yet, add the folder (Library → "+ Add collection") and open
it once — that is what Storylight is for — then:

- **`render_frames`** writes orientation-corrected JPEGs to a folder (the raw's
  embedded preview). **2048 px on the long edge** (its default) is crisp on
  screen wherever the source preview is at least that big; a 40–50 photo album
  lands well under 15 MB, which Pages serves happily. A photo is never
  enlarged: a source smaller than `long_edge` is written at its own size, and
  the reply names it with that size.
- **`render_frames` exports the camera's own rendition, not the person's
  edits.** It ignores the person's Develop edits (for example exposure, white
  balance, noise reduction, their own rotation or straightening) and their
  crop, so an album of picks they edited would show the unedited, uncropped
  camera versions. **The reply tells you which picks that affects:** when a
  frame it wrote has a Develop edit stored (a slider, crop, straighten, flip or
  rotation off its default), the reply ends with "N of these M frames have
  Develop edits that were not applied: <names>", and says nothing when none do.
  If you see that line, say which ones and let the person decide before
  anything is published. It reads each photo's edit as it is now, so a photo
  whose edits were all undone or reset is not named; `list_history` with
  `collection_id` and `filename` gives one named photo's Develop history. An
  export that applies the edits is not built yet (TODO #84).
- Pass **`min_score`** (e.g. 2.0) so a soft frame can't slip into the album —
  **after** looking at the grade histogram (`get_frame_metrics`): the sharpness
  score reads low-texture scenes (fog, haze, sky) as soft, so if a good-looking
  set grades mostly D/F, the score is wrong for this shoot — skip min_score and
  look at the frames. Otherwise it earns its keep: a
  blurry pick once did. It reports what it held back and a grade histogram of
  everything requested; tell the person rather than dropping a frame silently.

## 2. Choosing the photos

- Don't open hundreds of files. **Survey with contact sheets:** `get_sheet` with
  a `collection_id` and a `stride` shows every Nth frame of the shoot on one
  numbered sheet; with a `stack_id` it shows one pile. Pick finalists from those,
  then export only the finalists.
- **Cull near-duplicate bursts** — keep the single best of each run of similar
  frames. Storylight's piles are those runs, and `rank_stack` orders a pile
  best-first; `get_frame_metrics` checks a specific frame before you keep it.
- The piles are also a natural source of **album sections** (one per pile, or
  "the best of each pile") — a suggestion, not a template.

## 3. Building the page

- **Keep the content static.** Put the real content — the `<img>` tags, captions,
  headings, the set list — in **plain HTML**, not injected by JavaScript. Then it
  renders everywhere: with JavaScript disabled, inside link-preview crawlers, in
  editor snapshots. Use JS only for *extras* (a click-to-enlarge lightbox, ambient
  animations); have the lightbox read the gallery out of the DOM so there's one
  source of truth.
- **If you use the HTML `hidden` attribute, add this reset:**
  `[hidden]{display:none!important}`. Any `display:` rule on the element (e.g. a
  `display:grid` overlay) otherwise **overrides** `hidden`, and it never hides. This
  once let a full-screen intro overlay cover the entire page.
- **A masonry gallery** is one `<figure>` per photo inside a CSS multi-column
  container (`columns: 3` etc.) — mixed portrait/landscape flow naturally, no
  layout math.

### Typography traps (these cost the most time)

- **Single-weight display fonts get fake-bolded and ruined.** Decorative fonts (e.g.
  *Monoton*) ship in **one weight only**. Headings (`<h1>/<h2>`) are **bold by
  default**, so when you set such a font on a heading the browser **synthesises**
  bold by thickening the strokes — which closes up the font's fine internal detail,
  and it does so **differently on each computer** (looks fine on one screen, muddy on
  another). Always set **`font-weight: normal`** and **`font-synthesis: none`** on
  those elements.
- **Thin-line lettering needs contrast to read.** Over a busy photo, the gaps in a
  pinstripe/outline font wash out. Put a **soft dark backing** (a radial gradient in
  the scrim) directly behind the lettering so the detail reads on any display.
- **Don't blur detailed lettering.** A large blurry `text-shadow` glow bleeds into
  the thin gaps and fills them — use a **hard, zero-blur offset shadow** for depth
  instead.
- **Load web fonts from a CDN** (e.g. Google Fonts) with a real fallback stack, and
  test that the fallback isn't hideous in case the font fails to load.

## 4. The social preview (link unfurls)

When someone pastes the link into Discord, Slack, iMessage, or Facebook, they see
an Open Graph card. Get this right or the link shows as bare text.

- **`og:image` MUST be an absolute URL.** A relative path (`images/card.jpg`) will
  **not** resolve for those crawlers — use the full
  `https://<your-username>.github.io/<repo>/images/og-card.jpg`.
- Add `og:image:width` / `height` / `type`, `og:url`, `og:title`, `og:description`,
  a `twitter:card` of `summary_large_image` with `twitter:image`, and a
  `theme-color` (some clients tint the card with it).
- **Make a dedicated 1200×630 card image** rather than reusing a random photo — a
  darkened hero shot with the title over it reads well at that size. It can be
  built as a small HTML page and screenshotted at 1200×630, or with any image tool.

## 5. Hosting on GitHub Pages

1. Create a new **empty** repository (no README/license, so the first push is clean).
2. Push `index.html`, `images/`, and `README.md` to the `main` branch.
3. In the repo: **Settings → Pages → Build and deployment → Source: Deploy from a
   branch → Branch `main`, folder `/ (root)` → Save.**
4. It goes live at `https://<your-username>.github.io/<repo>/` within a minute or two.

### Caching bites twice — plan for it

- **Pages + its CDN** take ~1–2 minutes to rebuild and purge after a push. To confirm
  a change actually deployed, fetch with a cache-busting query (`?v=2` /
  `?cb=<timestamp>`) rather than trusting the first look.
- **Browsers cache the CSS/HTML.** After you push a fix, a **hard refresh**
  (Shift+reload, or Ctrl/Cmd+Shift+R) is what shows it — an ordinary reload can serve
  the old file. This is the usual reason a fix "didn't work" when it actually did.
- **Chat apps cache the link preview** per URL. Once a link has been shared, its
  unfurl can stay stale for hours; append a throwaway query (`?v=2`) or use a
  preview-debugger (Facebook Sharing Debugger, opengraph.xyz) with "scrape again" to
  force a refresh.

## 6. Verify before declaring done

- **Confirm images actually load**, not just that the file exists — a quick check of
  each image URL returning `200`. Distinguish "broken" from "lazy-loading not yet
  triggered" (an image just below the fold reports incomplete until scrolled to).
- **Test on a second computer or browser.** Font rendering, `font-synthesis`, and
  screen sharpness vary; a high-DPI monitor hides problems a standard one reveals.
  Several "still not sharp" reports traced to exactly this.
- **Responsive check:** the page must not scroll sideways on a phone; wide elements
  (tables, wide images) should scroll inside their own container.

## Quick checklist

- [ ] Photos exported with `render_frames` (2048 px, `min_score` set); held-back frames and frames written below 2048 px (a small source is never enlarged) reported
- [ ] Read the `render_frames` reply for frames with Develop edits that were not applied (it ignores edits and crops) and told the person
- [ ] Near-duplicates culled; captions written
- [ ] Content is static HTML; JS only for lightbox/animations; `[hidden]` reset present
- [ ] Single-weight display fonts set to `font-weight:normal; font-synthesis:none`
- [ ] Detailed lettering has contrast behind it and no gap-filling blur
- [ ] 1200×630 social card made; `og:image` is an **absolute** URL; twitter + theme-color set
- [ ] Repo total size reasonable (well under a few hundred MB)
- [ ] Pages enabled (`main` / root); verified live with a cache-buster
- [ ] Checked on a second device; no horizontal scroll on mobile
- [ ] It's public and indexable — a conscious choice for photos of identifiable people; no private data in the repo
