# The command palette

**Status:** v1.11 (2026-09-13: §0 amendments for today's main; v1.10 final otherwise), planner, for the Code Reviewer and then a
builder. JW 2026-09-13: "we should build the command pallet soon." Read §0 first. Sequenced **after** @docs/design/commands-and-ops.md Phase B
(#526): it uses `command_list` and `command_run` and nothing else from the
registry. JW's decisions from the 2026-09-05 conversation are marked (JW).

## 0. Amendments for today's main (2026-09-13, planner)

The plan below was written on 2026-09-05. Five things changed since; where
they disagree with the text below, this section wins.

1. **Enabled greying waits.** `command_list` on main takes no arguments
   (main.rs `command_list()`), and every command's `enabled` is `always`
   (commands/mod.rs). So build §7 without greying: every candidate row is
   enabled, Enter sends `command_run`, and a refusal comes back through the
   outcome as today. Show it in the strip (not only a toast) when the strip
   is still open. Greying rows needs `command_list {selection, screen}`; add
   that as its own later item only if refusals turn out to happen in normal
   use. Drop test 9's schema part if the schema is not in `command_list`'s
   reply; keep "every word names a registry id".
2. **Stack is stack** (item 150, #590). Use whatever names main has when you
   start; the word table and every user-visible string say "stack". If #590
   has not landed, do not rename code outside the palette's own files.
3. **Session filters.** "Picks only / Hide rejects" are being replaced by the
   Filter button's flag set (#593, on #591's `visibleStacks`: filter the data,
   not the UI). The search's "matches …" filter (§3a) is one more filter of
   that same list of stacks, a separate setting from the flag set (one
   control, one setting), cleared on its own. If #593 has not landed, apply it
   to the list the grid is built from, never by hiding tiles.
4. **More words.** `/winnow` (and `/survey` as its alias, #579) and `/show`
   (#592: `/show [pick|picked|normal|reject|rejected|p|n|u|r|x]`, any
   combination, e.g. `/show pn`; it sets #593's flag set) belong in the word
   table. #592 is built with this.
5. **No day estimates.** Ignore "2 days" and "½–1 day" in §11; measure and
   report hours.

The files are mostly new (`ui/palette.js`, `ui/palette-words.js`); keep edits
to `ui/library.js` to the `/` key and the hooks the palette calls, since
#593 and #590 are also in that file.

## 1. In plain English

Press `/` anywhere that is not a text field, in Library or Develop. A strip
opens across the top of the window, pushing the page down. Type; a list
filters as you go; ↑/↓ or the mouse picks; Enter runs; Esc closes. The first
word picks the command, by fuzzy match against both the command ids and a
word list the palette keeps (`pick` is `photo.flag.set` with the value baked
in; `poflse` finds `photo.flag.set` by letters in order). Later words are the
value, if the command takes one, and the photo, if you name one; without a
photo it acts on what is selected. A named photo is matched only among what
is open — the open stack, else the open collection; in Develop, only the
open photo — and the row shows its thumbnail so you can see you named the
right one before pressing Enter. The selection is never an implicit target:
`.` means "the current selection", and a command that acts on photos
needs a photo or `.` (JW: otherwise you could easily pick the wrong thing).
Commands that cannot run now stay in the list, greyed, with the reason.

The palette does not steal keys: P, X, U and the rest keep working; the
palette is how you reach everything else.

## 2. Why a top strip and not a modal (JW)

The Develop image is a native child window over the WebView; HTML cannot
paint on top of it, so a centred modal would disappear behind the picture.
The viewport's rectangle is set from a placeholder element through a
`ResizeObserver` (`ui/develop.js` ~1079), so a strip that pushes the page
down shrinks the image on its own — no Develop-specific code, nothing
overlaps, one component in one place in both views. Cost: one viewport
move/resize/render (~4.5 ms measured, CONTRIBUTING §6b). A sidebar was the
alternative (JW); it would sit in a different place per view and the Develop
right column is already full.

**Top or bottom** (JW, 2026-09-05: "I typically see the command palette at
the bottom but we can try top"): the reflow works at either edge, so the edge
is one CSS class (`.palette.top` / `.palette.bottom`) and a Settings toggle,
default **top**. At the bottom the input stays on the bottom row and the
result list grows upward from it, vim-style, so the row nearest the input is
the best match in both placements.

## 3. Grammar

```
/ <command> <target> [value…]
```

**Target first** (JW, 2026-09-05: `/caption . misty morning` reads right;
`/caption "misty morning" .` never did). Putting the target second also
ends quoting: the value is the rest of the line, because nothing follows it.

- `<command>`: fuzzy over (a) registry ids from `command_list`
  (`photo.flag.set`), (b) the palette's **word table** (§5). The best match
  is pre-selected; ↑/↓ moves.
- `<target>`: the **second token, required** for every command that acts on
  something: `.` for the current selection, or a token that fuzzy-matches a
  filename in the **target space** (§4). `/caption . misty morning`,
  `/caption 5811 misty morning`. For a stack command (`name`,
  `cover`, `sort`) `.` means the open stack when one is open, else the
  selected stacks. More than one target is not supported in v1.
- `[value…]`: everything after the target, verbatim, **no quotes ever**:
  `/caption . misty morning`, `/name . golden hour`, `/cover . 5813`. For
  an enumerated parameter it is matched against the enum (`/flag . pi` →
  `pick`); a missing required value opens a second list on Enter.
- **No implicit target** (JW, 2026-09-05, final after trying the
  alternative on paper: a value that starts with something filename-like,
  `/caption 5811 was the best`, would silently target 5811 — "ok I see how
  that's an issue. Go ahead and require the dot"). A command that acts on
  something with no second token is refused in the strip ("name a photo,
  or `.` for the selection") and nothing is sent. Commands with nothing to
  act on (`/undo`, `/redo`) take no target. `.` with nothing selected shows
  the command's `enabled` reason ("nothing selected").

Examples: `/pick .` · `/pick 5811` · `/poflse 5811 pick` ·
`/name . golden hour` (names the open stack; **Storylight never renames
files**, and no palette word suggests it) · `/caption . misty morning` ·
`/cover . 5813` (the open stack's cover becomes photo 5813) · `/undo` ·
`/s 5811` (search; §3a). `/pick` and `/caption misty morning` alone are
refused.

### 3a. Search (JW, 2026-09-05: "I also want to be able to search through files")

`/search <text>`, a palette word (not a registry command: finding a photo
is navigation, the palette's own business). `/s 5811` reaches it by fuzzy
match. Chosen over the bare form `/1234` because a first token that is
sometimes a command and sometimes a photo, decided by what happens to match
(`/img` → `image.*` or `IMG_…`?), is the kind of ambiguity JW ruled out with
the `.` rule. **Search never operates**: Enter navigates; `/pick .` then
acts. So the risk the `.` rule guards against does not return through it.

Two tiers in the one strip (JW, 2026-09-05):

**Here** — instant, every keystroke. Matches in the target space (§4): the
open stack, else the open collection; in Develop the open photo's stack is
not searched (Develop targets only the open photo), so `/s` there searches
the open collection and Enter steps to the result. Rows are photos with
thumbnails; in Library the matching tiles get the border as you type. Enter
scrolls to the photo and selects it (`/s 5811` ⏎ `/pick .` ⏎ is a flow);
Shift+Enter keeps the list.

**Elsewhere** — after **150 ms** with no keystroke (was 5 s, then 1 s; the full-text index answers in milliseconds,
#697; a Settings value, `palette.searchWideAfterMs`), the rest of the library, listed
*below a divider* so the local rows never move. No key widens it early (JW:
skip for now). Each row says where it is: `_T1A0234.CR3 · Juniper Picnic 91`,
`Sunset probly dup (collection)`, `golden hour (stack · Pisgah Walk)`.
Grouped by collection, at most 3 rows per collection then `+N more`, at most
8 rows in all. Enter on a photo row opens its collection and scrolls to it;
on a stack row opens the collection and the stack; on a collection row
opens the collection **as it is, with no filter** (JW, 2026-10-11, #753: "I was
searching for a title, found it, so I don't need a filter anymore"; it was
the search kept as a "matches …" filter, and a filter left from before is
cleared as the collection opens). The "matches …" filter is gone altogether (the
Tech Lead, 2026-10-11: nothing set it any more; "if JW ever wants a text filter
it will be designed fresh").

`+N more` is a row you can click (or reach with the arrows and press Enter): it opens its group in place (#757). The group's rows
appear where the row was and the row goes; the palette grows to at most 70% of the window height, then scrolls inside; the input keeps
focus. Typing on keeps it open (narrowing a list you opened should show all of the narrowed list); closing the palette closes it.

**Collection hits are tiles (JW, 2026-10-11, #754).** JW, on a screenshot of collections as plain text rows: "I'm wondering what it would look
like if it were three tiles, a preview image, title, a few stats like first date from photos and number of photos. Would have to be like 4x as
wide as tall?" After mockups, looking at the command grid (six across, each about 320 x 53): "what's this proportion? Seems like it would take up
at least 2 of these rows with the image..."; offered 4:1 or tiles on that grid two rows tall, he chose "Let's start with the 3:1". So a collection
hit is a tile on the command grid, one column wide and two command rows tall (about 320 x 106 in his window; the column is the grid's own and the row
height is a command cell's, measured, not a constant): the cover at 3:2 filling the tile's height (the collection's chosen cover, else its earliest
photo, from the thumbnail cache, never a decode), and to its right the title on one line, the date of its first photo ("Oct 5, 2026") and
"1,797 photos · 156 stacks" (a collection never opened says "not opened yet"). The text never overlaps: a tile too short for three lines puts the
date and the counts on one. The search row carries these facts (`library_search`'s collection hits have `facts`), so there is no call per tile. Arrows
move across and down the grid (down goes to what is below on the screen), Enter or a click opens the collection unfiltered (#753), and the selected tile
has a selected command's highlight. Stack and photo hits stay one line each, a whole line of the grid.

A first word that matches no command well (nothing starts with it or has a word starting with it) is a search
too (#695, JW: "/sun" should show the sunrise and sunset collections): after a short pause (`searchImplicitAfterMs`,
250 ms, not the 5 s of `/s`) the list shows the library's collections first, then stacks and photos, above the weak command
matches; Enter opens the highlighted one. A command that matches well still wins, so `/pick .` picks. While the wider
search is pending and nothing here matches, the line says "Nothing in this collection; searching the rest of your
library..." with a spinner instead of "no photo here matches"; once library results show that line is gone, and a library
search that finds nothing says "Nothing in your library matches ..." (#696).

What "elsewhere" searches: **catalog columns only** — filenames,
collection names, stack captions (the names table), and photo captions once
#529 adds them (a Storylight feature: `photo.caption.set`, a catalog
column, mirrored to the sidecar; JW: "captions … should be in our catalog
and should be easy to search"). **Not the
auto-tags** (review): they lived only in the per-photo analysis records on disk, and
`search_by_tag` over 50k frames measured 5–12 s warm (audit QLT-15 / MCP-6). Since #697 each photo's tags are a
line in `photos.tags`, kept by the camera-info pass, the measuring passes and hand corrections, and searched with
the rest (#530). One read-only query, `library_search {text, limit}`, an async Tauri command whose body runs in
`tasks::run_job` (never a sync command, CONTRIBUTING §6b), now over the trigram full-text index (schema v24:
`collections_fts`, `stacks_fts`, `photos_fts` over filename, caption and tags, kept by triggers): every word of the
text must match, in any order, a word may be part of a longer one ("lis" finds "Sunrise with Lisbon"); one- and
two-character words filter with `instr`; a word of 4+ letters that is not a word of the library is also tried as
the words one or two slips away (typos), and those rows come last, marked `~`. Collections, then stacks, then
photos; a word start before a mid-word match. Under a millisecond warm, 14 ms the first query (JW's catalog);
debounced to the pause.

**Scrolling the elsewhere rows**: ↑/↓ cross the divider; the strip never
grows past its 8 rows, it scrolls.

## 4. Target space (JW: "only an open collection or, if a stack is open, the open stack")

| Where you are | Filenames matched |
|---|---|
| Library, no stack open | the open collection's photos (`groupings[].frames`) |
| Library, a stack open | that stack's frames only (`openGrouping`) |
| Develop | **the open photo only** (JW, 2026-09-05); `.` and its filename both name it, nothing else matches |
| Home (Welcome) | no photo targets. `/` opens the palette here too (#831): an empty line leads with the library's collections as tiles (Enter opens the highlighted one), then the commands that make sense with nothing open; typing a name finds collections, stacks and photos across the library, as everywhere. A word that needs a collection (`needs: "collection"` in `palette-words.js`: pick, name, winnow, search, show...) or Develop (`needs: "develop"`: copy, crop, eyedropper) is not offered, so nothing acts on the collection that was open last. |
| Import, Analysis, HDR, Settings, Dev | the same as Home, without the tiles: `/` opens, the collection-only words are left out, search still finds anything by name |

Never another collection, never the whole catalog. The match runs over
`filename` (and the stem without extension, so `5811` finds `_T1A5811.CR3`
and the camera JPG `_T1A5814.JPG` is a different photo).

**Confirmation** (JW: "highlight or put a border or have the image blink"):
every photo candidate row shows the filename **with its thumbnail**
(`thumbSrc`, cached) — this works in Develop too, where there is no grid.
In Library, when the match has narrowed to one, its tile also gets a
`.palette-target` border and is scrolled into view. If the photo is inside a
collapsed stack, the **stack's tile** gets the border while typing; the
stack is opened only when the token is accepted with Tab or Enter, never on
a keystroke (review: opening and closing drawers as the match narrows and
widens would reflow the grid under the strip). Enter is refused while more
than one photo still matches (the strip says "2 photos match: …").

**What "the selection" sends** (review): the palette passes the selection
*as it is* and never expands it — in Library `.` sends `{ stacks: [keys of
selectedGroupings], frames: [paths of frameSelection] }`, in Develop
`{ frames: [the open photo] }`; a photo token sends `{ frames: [that path] }`. Whether a selected stack means all its
frames (as flagging a rubber-banded stack does today) or its cover is the
**command's** rule, applied in its `enabled` and `run`, so the palette, the
keyboard and MCP get the same answer. Test 10 pins that the palette sends
the selection verbatim.

## 5. The word table (the palette's own aliases; the commands know nothing of it)

`ui/palette-words.js`: `[{ words: ["pick"], command: "photo.flag.set", params: { flag: "pick" }, label: "Pick" }, …]`.
Several words may point at one command; a word may carry a value. Starting
set: pick, reject, unflag, flag; name (a stack's caption; not "rename", which
reads as a file rename and Storylight has none); caption (a photo's, #529);
cover; sort time, sort
rating; keep; dissolve; reset drafts; undo, redo; open; close. Labels come
from the registry row unless the word entry gives one. A test checks every
entry's `command` is a registry id and its `params` validate against the
command's schema.

## 6. Matching and ranking

One function, used for commands, words and filenames: lowercase both;
score = exact (4) > prefix (3) > start of a word or dotted segment (2) >
in-order subsequence (1) > no match. For ids, "word" means a dotted
segment, so `fs` → `flag.set`. Ties: most recently run first (a per-machine
list of the last 50 runs in `localStorage`), then alphabetical. Show at most
8 rows; the strip says "+N more" when cut.

## 7. Enabled, and running

On every keystroke the palette asks `command_list { selection, screen }`
(one Tauri call, debounced 50 ms, cached for the same selection) and reads
each candidate's `enabled` reason. Disabled rows stay, greyed, with the
reason in small text (JW's preference, confirmed: greyed, not hidden).
Enter on a disabled row does nothing but flash the reason.

Enter on an enabled row sends `command_run { id, params }` **and does not
await it** (commands-and-ops §3.5b): the strip closes, the screen repaints
from the fact, and the outcome subscription for that request id shows a
failure as a toast if one comes. The receiver checks `enabled` again on
receipt, so the palette's check is advisory.

## 8. Keys and focus

- `/` opens, when focus is not in an input, textarea or contenteditable and
  no dialog is up. In Develop the same — **with one check first** (review):
  after a click on the photo, keyboard focus may sit in the native viewport
  window, not the WebView, and a keydown would never reach JS. The viewport
  WNDPROC (`main.rs` `viewport_wndproc`) handles mouse messages only; it
  already forwards the mouse back button as `viewport://mouse-back` for a
  related reason. Develop's existing key handlers (`develop.js` ~1090 the R
  key, ~1943 arrows/P/X/U) have the same exposure, so Phase B's first step
  is a by-eye check on the real app: click the photo, press `/`, `→`, `P`.
  If they reach JS, nothing to do. If not, the fix is one of: on
  `WM_LBUTTONDOWN` hand focus back to the WebView (`SetFocus` on the
  WebView2 child, found by class name under the main window), or forward
  `WM_KEYDOWN`/`WM_CHAR` from the WNDPROC as `viewport://key` the way the
  back button is. Prefer returning focus: it fixes every key at once and
  keeps the keyboard in one place. Record the result in the PR.
- Esc closes and restores focus to where it was; the page moves back up.
- ↑/↓ move; Tab accepts the highlighted command and moves to the value or
  photo; Enter runs; Shift+Enter runs and keeps the strip open with the
  text cleared (repeat culling: `/pick 5811` ⏎ `/reject 5812` ⏎).
- While the strip is open, the single-letter hotkeys are off (typing goes to
  the strip); P/X/U work again the moment it closes.

## 9. Files

| File | Change |
|---|---|
| `ui/palette.js` (new) | the component: open/close, grammar, matching, rows, confirmation border, `command_list`/`command_run` calls, recent list |
| `ui/palette-words.js` (new) | the word table |
| `ui/index.html` | the strip's markup at the top of `body` and its CSS; `.palette-target` border |
| `ui/main.js` | the `/` key hook (where the global keydown lives, ~340); dialog guard |
| `ui/library.js` | `paletteTargets()` → the current target space; `markTarget(path)` (border + scroll + open stack) |
| `ui/develop.js` | `paletteTargets()` returns the open photo only; nothing else — the viewport follows the page |
| `app/src-tauri/src/commands/` | nothing new; `command_list` must accept `{selection, screen}` (it does per commands-and-ops §3.3) |

## 10. Tests (ui-smoke, fail first)

1. `slash opens the palette outside text fields and not inside one`.
0. `a command that acts on something is refused without a dot or a photo token and nothing is sent; a dot sends the selection`.
12. `the target is the second token and the value is the rest of the line, never quoted` (`/name . golden hour`; `/caption 5811 misty morning` → photo 5811; `/caption misty morning` refused: no target).
13. `/search and /s list matching photos with thumbnails in the target space; Enter scrolls to and selects; in Develop Enter steps to it`.
14. `elsewhere rows appear only after the configured pause, below a divider, without moving the local rows; a collection row opens it with the search as a session filter` (fake clock; `library_search` stubbed).
15. (Rust, `library_search`) `matches filenames, collection and stack names and captions, never reads analysis records, is capped by limit, and answers in under 50 ms on a synthetic 10,000-photo / 200-collection catalog built by the test` (timed; no corpus needed, so never SKIPs).
2. `poflse ranks photo.flag.set first; pick ranks the pick word first; fs matches flag.set by segment start`.
3. `a photo token matches only the open stack when one is open, else the collection, never another collection`.
4. `a narrowed photo shows its thumbnail in the row and borders its tile; Enter is refused while two match`.
5. `a disabled command is greyed with its reason and Enter does nothing`.
6. `Enter sends command_run with the selection as target and does not await; a failed outcome shows a toast`.
7. `Shift+Enter keeps the palette open with the text cleared`.
8. `opening the palette in Develop shrinks the viewport placeholder and closing restores it` (assert on the placeholder's rect, not the native window).
9. `every word-table entry names a registry id and its params validate against the schema`.
10. `the palette sends the selection verbatim (stacks and frames) and never expands a stack into frames`.
11. `a photo inside a collapsed stack borders the stack tile while typing and opens it only on Tab or Enter`.

## 11. Phases

**A (2 days).** Library: strip, grammar, commands + words, photo targets
with thumbnail rows and the tile border, enabled greying, run. Tests 1–7, 9.
**B (½–1 day).** Develop: first the focus check from §8 (and its fix if
needed), then `paletteTargets()` = the open photo, test 8; confirm the
viewport reflow and the keys by eye on the real app. **C (later, JW).** Not typing
the whole filename: a picker that shows the target space's thumbnails and
lets you click one into the token — JW: "for now let's say you do type the
filename".

## 12. For JW (recommendations in brackets)

- **Q1.** Shift+Enter as "run and stay open" for repeat culling? [yes]
- **Q2.** The recent-use list is per machine (`localStorage`), not in the
  catalog? [yes; it is a convenience, not data]
- **Q3.** Decided (JW): the target is the second token, always required
  (`.` or a photo); the value is the rest of the line, no quoting. Test 12.
- **Q1/Q2.** Decided (JW): Shift+Enter runs and stays open; recent-use
  ranking per machine.

## 13. As built (2026-09-13, Dev-2, Library; Develop's keys unchecked)

Built as §0 says: no greying (a refusal shows in the strip and nothing is sent), "stack" in the words,
#592 `/show` with it, and #773's `/border` (a setting word, like `/show` a view word with no registry command: `/border <flagged|selected|active> <1-4>`, `/border wash <0-60>`, `/border` alone shows the four values; it sets the same settings as Settings > Culling). Where the code differs from the text above:

1. **Views stay in the UI.** `/search`, `/winnow` (`/survey`) and `/show` are palette words with no registry
   command: commands-and-ops §3.3a keeps `view.*` local until an agent or a test needs one, so there is no
   `view.filter.set` row in Rust. The filter is now a set of flags (`FILTER_LETTERS` in library.js; the three
   buttons are presets) and a set with no button shows "Showing: rejected".
2. **`.` sends what the keyboard sends.** `photo.flag.set` takes `paths`, not stacks, so a selected stack is
   expanded to its frames exactly as P/X/U do on the grid; test 10 is "sends the same paths as P".
3. **`/cover`** is `stack.cover.set {collection, cover}`, which is the *collection's* cover: `/cover 5813` and
   `/cover . 5813` both pin that photo; `/cover .` alone uses the one selected frame.
4. **A photo token matches in a row** (exact, prefix, inside), never as scattered letters; a command token
   matches as §6 says. An exact filename or stem beats longer names that contain it.
5. **Not built yet:** `/caption` (#529; captions are not searched either, there is no column), the Develop focus
   check of §8 (by eye, on the real app), `name`/`cover` words for several stacks. The word table has no `dissolve`, `keep`, `sort` or `reset
   drafts` because the registry has no command for them yet.
6. **Tab** on a photo row opens a collapsed stack (never a keystroke); Enter on `/search` goes to the photo
   (opening its stack); Enter on a command runs it without opening anything.
7. **By eye, on JW's build (a gap in ui-smoke):** open `/` in Develop and check the photo moves down and back.
   The native photo follows main.js's existing ResizeObserver on the placeholder; ui-smoke asserts only the
   placeholder's rect, because the observer needs rendered frames a loaded machine does not always give.
   The same build is where to check that keys reach JS after a click on the photo (§8).
8. **A target is only what the filter leaves on screen** (Code Reviewer's nit): `paletteTargets` reads
   `visibleStacks` (and `framePasses` in an open stack), so a match never names a photo with no tile.
   `/back` (#613) is a view word: it calls `goBack()`, what Esc and the side button do.
9. **Elsewhere is built** (tests 14, 15). `Catalog::search` / `library_search {text, limit}` return collections,
   then stacks, then photos (a stack hit carries `member`, the filename of its first frame, so Enter can open
   it). The UI asks once `palette.searchWideAfterMs` (150; the index replaced `LIKE`, #697) passes with no keystroke, and drops the rows at the
   next keystroke. Rows: a divider, then hits grouped by collection (3 each, "+N more in <collection>"), 8 rows
   in all; the list scrolls past that. Enter: a photo or a stack opens its collection at that frame
   (`enterCollection(c, filename)`); a collection opens as it is, with no filter (#753; the "matches ..."
   filter that used to be kept here is gone).
10. **Top or bottom** is `#palette.top|.bottom` and a select in Settings (applies at once). At the bottom the
    element is moved to the last row of the body grid and its list is `column-reverse`. Both this and
    `searchWideAfterMs` live in `localStorage` (`storylight.palette.settings`), not in the typed backend
    Settings: they are per-machine conveniences like the recent words, and the dialog's Save does not carry them.
