# Storylight app — what exists today

Companion to [SPEC.md](SPEC.md) (what we intend) and [slcli.md](slcli.md) (the
CLI). This file is what is *actually built*, why it is shaped that way, and
where the sharp edges are. Written for whoever — human or model — picks this up
next.

**Run it:** `cargo build -p storylight` then `target/debug/storylight.exe`.
The repo's `.cargo/config.toml` builds through sccache, so it must be installed
(`cargo install --locked sccache --no-default-features`; CONTRIBUTING 1).
There is no `tauri dev` step; the UI is plain HTML/JS in `ui/`, embedded into
the binary at compile time, so **a UI-only change still needs a rebuild**, and a
rebuild fails with "Access is denied" while the app is running. Kill only the
process id you recorded when you launched that process yourself; if the exe
holding the lock is JW's (the main checkout's `target\debug`), don't kill it:
ask JW to close it (CONTRIBUTING 3). `scripts/build.ps1` asks an app built in
your own checkout's `target\` to close its window and, if it is still open after
15 s, stops the build rather than killing it.

**⚠ Agent/CI landmine — MSIX AppData virtualization.** A Storylight process
launched from inside the Claude desktop app's shell (any Claude Code session,
including subagents) inherits Claude's MSIX package identity, and Windows
redirects part of its `%APPDATA%`/`%LOCALAPPDATA%` file I/O into
`%LOCALAPPDATA%\Packages\Claude_*\LocalCache\{Roaming,Local}`. The paths look
identical in code and in the shell. **It is not a separate universe:** a file the
container has no copy of is read and written in the user's real folder. On
2026-11-21 a dev build launched from an agent shell opened JW's real catalog and
log, wrote his real catalog backups, and left its SQLite `-shm`/`-wal` in the
container (a split that can corrupt a database). On 2026-08-08 the same kind of
launch had written a separate catalog into the container. Which one happens
depends on what the container holds, so an agent-launched exe can never be
assumed to be isolated from the user's data. Reads from the agent
shell (python, `ls`, `tail`) see the merged view (see below): a file the container
has no copy of is read from the user's real files, one it does has the container's
copy, so a read can be either universe. This cost us a confusing
"data loss" hunt on 2026-08-08 (two apps open side by side, one full, one
empty). The agreed statement (#453, the same in every doc): **the merged view**: writes from an agent shell go to the container (`%LOCALAPPDATA%\Packages\Claude_*\LocalCache\Roaming\Storylight`); a read gets the container's own copy of a file if it has one, and otherwise falls through to JW's real file (seen 2026-10-11: a listing of `%APPDATA%\Storylight` from an agent shell showed `catalog.slcat`, `catalog-backups` and the WAL, which the container does not have, beside container copies of the older backups). So a read can be either universe. Before trusting one, check whether the container holds its own copy of that file and compare its mtime with the running app's. To operate on the user's real AppData from an agent session, go
through an unpackaged intermediary — e.g. write a `.bat` and launch it with
`explorer.exe <path-to-bat>` — and use an unvirtualized directory (like the
user's home root) as the exchange mailbox.

## Terminology

**Library** is the place in the UI. **Catalog** is the technical term for the
data store (SPEC L-5.1's `.slcat` — built; see
[architecture/data.md](architecture/data.md)). Lightroom draws the same line,
and JW uses both words interchangeably in conversation, so the UI commits to
"Library" and only internals say "catalog".

The hierarchy is **library → collection → stack → image**:

| Level | What it is | Where it comes from |
|---|---|---|
| Collection | one imported shoot | a folder on disk + an import record |
| Stack | a run of visually similar frames | drafts from clustering; kept stacks from naming / carving by hand |
| Image | one file | — |

**All stacks are persisted rows** with a `draft` flag. A **draft stack**
(`draft=1`) is the algorithm's suggestion — disposable, a re-cluster may replace
it. A **kept stack** (`draft=0`) is a user decision — merge/carve/split/name — and
re-clustering never touches it. Any edit promotes a draft to kept. Since schema
v14 the catalog is a tree of positioned elements (`entries`,
docs/architecture/data.md): a photo is in one stack, loose in the collection
(placed: a single, or dissolved/dragged out), or has no entry yet (not
grouped). Opening a collection *reads* its stacks (no re-cluster); clustering is
incremental (groups only photos with no entry). Every membership edit is
`update_stack`; the grid's order is `stack.order.set`. (Code and catalog scopes still
say `grouping` for compatibility.)

## Views

`ui/index.html` holds all four views (Home, Import, Library, Develop);
`main.js` owns Import + Develop plus shared helpers and the header (Tasks
button, the System-Health pill, logging), and the Library's files (see below, #106: what was `library.js`) own Library + Home
and is loaded second so it can use main.js's helpers.

The System-Health pill opens a dropdown of the component scores. Its last line
names the running build: git branch, short hash (a trailing `+` means the tree
was dirty) and build time. `build.rs` stamps them into the exe and the
`build_info` command returns them, so a worktree build and the main-checkout
build, which share an exe name, can be told apart. A `wt/*` branch shows in the
accent colour. The line wraps inside the dropdown's fixed width.

### Home (`home.js`, `home_data` in `library_cmds.rs`)

The landing screen (the app always opens on Home; the first Library visit of a
session reopens the last collection you had open, `restoreLocationOnce` in
`home.js`, and only the selection is lost; a collection that is gone lands at
the Library root): a **packed, gap-filling grid** (packery-style, done natively
with CSS grid dense-flow — no library). In priority order — an Import tile,
recent **collections** (a crossfading slideshow cover with a strip of **square**
per-scene nominee chips over its lower edge), kept **stacks** (the same
scattered-prints render as the catalog, via the shared `stackSheets`;
single-image stacks are skipped — a stack of one reads as a stray photo), and
**filler** photos (plain 1×1 tiles that plug gaps and carry the layout to the
bottom edge).

Columns are **`1fr`**, so the browser divides the real content width — the grid
fills the window exactly and never overflows the right edge at any size; only the
column count and a matching (square-ish) row height are computed in JS, from the
content box. A collection tile's **size is driven by how many images its folder
holds, relative to the rest of the library**: every folder's media count
(the catalog's own count from one grouped read, carried in `home_data`'s reply so the first draw already has the sizes; #1059) goes into a 10-bin **quantile** histogram (equal-frequency,
top/bottom 5% trimmed — so the size mix is the same shape for any library, not
squashed by a right-skewed one), and a collection's bin picks a **size tier**:
small `2×2`, medium `3×2`, large `4×3` cells (~50 / 30 / 20% of collections). A
collection the plan draws takes its folder listing's exact count instead (a registered-but-
unimported folder has few/no catalog rows), so its own tile is never sized by a short catalog count. Orientation swaps the medium/large tiers to a portrait footprint (`2×3`,
`3×4`), decided from the catalog's stored display-oriented `photos.width/height`
(schema v12) where present, else by probing several of the collection's own
thumbnails (physically EXIF-rotated, so natural w/h is reliable);
small tiles stay square, and the dense grid re-packs itself.

Because every footprint is a small integer and 1×1 fillers plug the gaps,
`grid-auto-flow: dense` composes tightly. Fillers are drawn from the collections'
and stacks' **own frames** (recent photos first, then per-scene nominees, then
samples — so a fresh catalog with no develop history still fills), skipping
frames already on screen as a cover/chip, and each is **verified to load before
it is drawn** (a broken/missing thumbnail never lands in the grid). A dense-pack
simulation (`packHeight`) sizes the filler count to complete a flush rectangle
and at least fill the viewport. Collections and stacks are never dropped to fit;
the page scrolls if the essentials overrun. Hovering a stack scrubs between three
of its frames, each at the angle it holds in the stack. `home_data` refetches on
every visit (cached layout paints instantly first); the count histogram is
fetched alongside and the tiles re-size to their real bins when it lands. Resize
is **debounced** — the `1fr` columns stretch fluidly during a drag, so the grid
is only rebuilt once the drag pauses. The `TILE_TIERS` table and
`HOME_UNIT_TARGET` at the top of the "home sizing" block in `home.js` are the
tuning knobs.

### Import (`crates/ingest`, `app/src-tauri/src/ingest_cmds.rs`)

Detects cards by looking for a `DCIM` folder on every drive letter. Groups their
media into **events** by capture-time gap — hour-scale by default, because an
event is a whole shoot, the thing you name and import once. (See SPEC L-5.9a:
this is deliberately *not* the minute-scale threshold used for culling scenes.
On a real card, 90 s gave 77 events where an hour gave 11.)

- Capture time comes from **file mtime**, not EXIF. On a camera-written card the
  mtime *is* the capture time and reading it is orders of magnitude faster than
  parsing EXIF for thousands of files.
- Import copies with a 1 MB streaming loop, **preserves mtime** (a plain copy
  stamps today's date on every file — this bit us once already), hashes the
  source as it streams (blake3), and flushes the copy (a flush error fails the
  frame; a timestamp that cannot be set is ignored). Before the copy is
  published under its real name, `copycheck` compares its size with the
  source's and reads its header: the box sizes of a CR3/MP4/MOV (a movie may
  begin with any box whose type is text), the byte-order mark, magic number and
  first IFD of a TIFF-based raw or tif (a later IFD that points out of the file
  ends the check, accepted), the signature of a RAF, JPEG, PNG or AVI. It reads
  a few small pieces of the file and rejects only what is certainly broken (a
  copy cut short, a zeroed or wrong header, a box or the first IFD pointing past
  the end), so the command returns as soon as the copy is done. A file that
  fails is reported in `failures` and nothing is left at its name. The one
  exception is a file on the card that is itself broken (0 bytes, or cut short
  because the card was pulled or the battery died): when the card's own file
  fails the same header rule in the same way, the copy is faithful to a file
  nothing can make whole, so it is published exactly as it is and named in
  `ImportOutcome.warnings` (returned with the import result: one sentence per
  file, naming it and what is wrong with the card's own copy) instead of
  `failures`. It counts as copied, its hash is kept and verified like any fresh
  copy, and the rest of the event is unaffected: the record can be verified,
  Finish import has nothing left to copy, and Delete from card works by the
  usual rule (a file leaves the card only once a file with its size and hash is
  found at the destination). A wrong size, or a header that fails differently
  from the card file's own, is still a failure: the copy is damaged. The quick
  check adds nothing to the progress event's `bytes_verified`, which counts only
  bytes whose hash has been compared: a file found already there and, when the
  verify runs inside the import, each copy as that pass reaches it.
- That quick check cannot see a flipped bit inside the picture data. When the
  **Read every file back after import and check it** setting
  (`verify_after_copy`, on by default) is on, a background chore of kind
  `verify` (Io resource, class chore: it waits at red like the other chores and
  never delays an import) hashes each freshly copied file from the library
  drive, one at a time, and compares it with the hash taken while copying. The
  hashing runs on a thread of its own at the lowest OS priority, like the
  library's chore pools, so its CPU use yields to culling; its disk reads keep
  normal I/O priority. It runs whenever files were freshly copied, also when other files of
  the import failed. When at least one copy was checked, none is bad and no
  file of the import failed, the import's record is marked verified (one
  conditional UPDATE of the row, only if it is still the record the import
  wrote), `ingest://verify-progress` (`key`, `destination`, `done`, `total`,
  `current`: the file it is about to hash, counted from 0) is emitted ahead of
  every file, and `ingest://verified` (`key`, `destination`, `ok`, `checked`,
  `bad`, `moved`) says how it went. A bad copy (there, and not what came off
  the card) is logged and named in the event; it is not moved or deleted, and
  its photo is marked (`photos.verify_failed`, schema v20, #565): a bottom-left
  amber `≠` badge on its tile with *Copy again…* (the Import screen, where the
  card is) and *Dismiss*, and a *Copy check* line in the Info card. Nothing is
  blocked: a bad copy is still the best file there is. A new mtime or a Dismiss
  clears the mark. A
  copy that is no longer there (moved to a new collection, or recycled, since
  the import) is not bad: it is logged and listed in `moved`, not checked, and
  does not keep the record from being marked as long as at least one copy was
  checked, because Delete from card hashes every card file against its copy
  again and keeps any file that has none. When every copy is gone (the library
  drive unplugged, the folder renamed) nothing was read: `checked` is 0 and the
  record stays unverified. With the setting off the record stays unverified
  when files were freshly copied, and Delete from card is not offered.
  An import that is not verified as a whole (a file failed to copy, or its verify never finished) can still delete from the card
  the photos that have an identical copy (#132): the button counts them first (`ingest_delete_preview`, read only), the confirmation names
  the count and the photos that stay, and the delete is sent as `partial`; the per-file check decides, so a card file with no identical
  copy is never deleted. Unfinished events offer it as *Delete the copied photos from card* beside *Finish import*.
  `import_group(verify: true)` runs the same verification before it returns
  (tests, `rawler_check`); the app passes `false` and starts the chore.
- **A primary import returns at once and the Library opens its collection
  (#559, docs/design/import-flow.md).** the row `ingest.import.run` (formerly the Tauri command `ingest_import`; #1074) creates the folder,
  writes the import record as started and adds the collection (named after the
  event) before the first byte, then answers `{destination}` and nothing else;
  the copy goes on as the job it is, and its outcome arrives as the
  `ingest://done` event (`key`, `destination`, `outcome`, `record`; or `key`,
  `destination`, `error`). Each file the copy publishes is collected into a
  250 ms batch (`landing.rs`): one `photo_add` transaction, then one
  `photo.added` fact (`collection`, `paths`, `mtimes`) after the commit.
  `ui/main.js` goes to the Library on the early reply and builds the done card
  from `ingest://done` (`importFinished`, also used by an extra copy, which keeps
  the awaited answer, makes no collection and announces no file).
- **What an import takes from a card (#295).** Raws and pictures are imported and catalogued; video and
  the camera's own other kinds (`ALONG_EXTS`: HIF/HEIF/HEIC, CRM, WAV) are copied along with their event,
  size- and hash-checked, and not catalogued (only `is_media_path` kinds get a catalog row). Any other file
  under `DCIM` that is not camera housekeeping (`.THM`, `.CTG`...) is *skipped*: `ingest_skipped` names
  them, the Import screen says so above the events ("N files on this card are not imported"), and Delete
  from card adds that formatting the card would lose them. Nothing is copied or deleted for them.
- **The Import screen follows the verify** (`ui/main.js`). The import's reply
  comes before the verify, so a fresh copy is never verified in it. The **done
  card** says what was copied and, in its headline, where things stand:
  *Copied* with a line "verifying file N of M" (moved by
  `ingest://verify-progress`: only the line is rewritten, never the card) while
  the verify runs, which is when the setting is on and files were copied;
  *Imported and verified* with **Delete from card** (not for an extra copy,
  which never changes the record) once the record, read again after
  `ingest://verified`, says verified, or at once when every file was found
  already there (compared with the card during the import); *Imported with
  problems* when a file failed (`failures`, red, the first three) or a copy
  failed the verify ("N copies failed verification: names", red, with
  **Copy again**: the finish path, Finish import into the same folder, which
  hashes both sides of every file and, because it never overwrites, writes a
  numbered copy such as `IMG_0001-2.CR3` of a file that differs; offered for a
  primary import only, since the finish path rewrites the record's
  destination); *Copied, not verified* when the verify ended without marking
  the record (every copy was gone, so nothing was read); and *Copied* alone,
  with no verifying line, when the setting is off. Under the headline, amber:
  `outcome.warnings`, one line per broken card file (the first three, then "and
  N more"), and dim: "N moved or removed since the copy, not checked". An
  event's row has the badge **Imported & verified**, **Copied, verifying…**
  (this session knows a verify is running for that folder: an import's reply
  that copied files with the setting on, or a progress event, starts it;
  `ingest://verified` ends it), or **Imported, NOT verified** with a
  **Verify** button for a finished, complete record that is not verified (the
  verify never ran, or ended with a bad copy or without marking it, or the
  setting is off): it runs the same finish path, so every file is compared
  with the card's and only what is missing or differs is copied. **Finish
  import** stays for an import that broke off. When `ingest://verified` ends a
  verify the screen reads the event's record again (`ingest_scan`, the only
  command that returns it) and redraws that event's row and done card in place,
  so Delete from card is not refused by the record from before the verify.
  There is no per-photo badge in the Library grid: it needs a catalog flag.
- A file already present is **not** assumed good: both sides are hashed before
  it counts, and a different photo of the same name gets a numbered name rather
  than being overwritten. A file found that way was compared with the source
  during the import, so it needs no verify of its own. The record's flag
  controls deleting originals, so it must never over-claim.
- Delete from card refuses unless a verified import of the event exists, and
  then removes only the frames that are on the attached card (found by the
  volume id in the event's key, under its `DCIM`) and whose identical copy
  (same size and blake3, possibly under a numbered name) is in the imported
  folder right now; the rest are kept and reported. It refuses outright when
  the imported folder is on the card or its drive. Removable media has no
  Recycle Bin.
- **Storylight never writes to a source card.** All state lives app-side.

### Library (`crates/library`, `app/src-tauri/src/library_cmds.rs`)

The Library page's **View** button (#871) shows the collections as Covers (one cover each, the default), Prints (each collection as a fanned stack of up to five of its photos, from `library_prints`: its picks, then each stack's first frame, then photos spread across the shoot; read from the catalog alone) or Photos (every photo under a header per collection: a disabled row until it is built). The choice is kept per collection set in the webview's storage (`sl.libraryView.<set>`).

**Folders in the page (#896, was Overflow, #884).** Settings > Organize > Folders is ONE list of the folders Storylight looks in (JW: "a list of all folders where it looks for images"): each with its folder name, its path, an Online or Offline word (`folder_states`, one `is_dir` per folder), "imports go here" on the one that holds the import folder, **Read now**, Remove and "+ Add a folder"; the folders a folder skips and the ones it marks Sensitive are shown and not edited there. Settings > Import has **Import into**: the default import folder, a folder inside one of the listed ones (the folder pattern applies below it). The list (`folders`) with `import_destination` is the only thing the program reads (#1137): the default folder is the writable one that holds the import destination (`Settings::default_import`). The stored blob also carries `library_root`, `library_more`, `overflow`, `library_exclude` and `library_sensitive`, spelled from the list, for v1 and 1.0.1; they are read only from a blob with no list, and a caller that sends one to `ingest.settings.set` is refused. Beside the catalog `media-resources.json` holds the list for a rebuild after corruption (the older `library-root.txt` and `overflow-roots.json` are read only when it is not there). A refusal (two folders overlapping, an import folder outside the listed ones: `import_destination:`) is said under the field; a folder on a drive that is not there saves. The folder imports go into cannot be removed while the import folder is inside it. **Read now** sends `library.sync.run` with that folder's `path` (Synchronize of it alone, with its own skipped and Sensitive folders): while it runs the row's button is Cancel with the folders read so far, and the task's report is one line beside the list. **Add new folders automatically** (#1138, ticked unless unticked): one low-priority thread looks at each such folder once the splash has gone, when the window comes to the front (at most every 15 minutes a folder) and when a folder that was not there comes back, and adds only the folders that are not collections yet (`Catalog::add_new_folders`: a removed one stays removed, nothing is marked missing). It waits while an import, a move or a Synchronize runs and while the disk is full or red, and says "3 new folders in Pictures" only when it added something. On the Library page a collection whose drive is not there says **Offline** (tile, Photos header and the collection's own header; a collection whose folder is gone from a drive that is there still says "Not found on disk"). With more than one folder listed a button for each folder, named by the folder (Photography, media), splits the list on the tile's `place` (the listed folder that holds it; one in none shows with the import folder's), in every collection set; the choice is kept per set (`sl.libraryPlace.<set>`, the folder). A Sensitive collection of a read-in-place folder is blurred like any Sensitive one.

**Words for photos (#790 step 2).** Where the image-text model's TEXT side is installed (`clip_b32_text_int8.onnx` and `clip_b32_tokenizer.json` beside the image model; `describe_words::words_available`), two things switch on, and only there: (1) an editable list of tag words (Settings > Organize > Words for photos; a file `describe-words.json` in the local data folder, edited as `word | cut | other phrasing; another`): each word is encoded by the text tower and a photo gets the tag when its margin over the neutral prompt reaches the word's cut, a word with no cut being kept for the search only; saving writes the tags again in the background. The default list is the baked table's eight words with the cuts of the 16-of-20 eye check, so the default tags are the shipped ones. (2) Search by words: the palette's search shows, under "photos that look like ...", the photos whose stored image embeddings are closest to the typed phrase (`library_words_search`; Sensitive and shut Locked collections left out), and Claude's `photo_search` takes `words` (any phrase). The text side is a CLIP BPE tokenizer read from `tokenizer.json` (`crates/vision/src/clip_text.rs`, ids equal the Python tokenizers' on 53 phrases) and the text tower on the CPU (2.5 ms a phrase); no photo is decoded or measured again. Without the files nothing of this shows, runs or logs, and the baked words make the tags as before.

Lists collections from the catalog, then clusters one into **draft stacks**.

Opening a collection never blocks: the scan runs on the isolated index pool and
**streams partial results** — stacks form, slide, and merge on screen while
fingerprinting continues (adaptively: a warm re-open renders once with no
intermediate flash; a new stack is placed where capture order puts it, before the
later stacks already on screen, not at the end, and the view follows it only when
it is the latest; #225), with a progress bar,
**a collection an import is filling is not scanned as a whole (#559):** the
header reads "importing N of M", each `photo.added` fact appends its photos at
the end of the grid as loose singles (no tile already on screen moves; each fades
in 200 ms after the one before it, 50 ms apart, `--arrive-fade`/`--arrive-step`
in `index.html`), a drawer or Develop ignores the fact, grouping waits for the
first 10 photos and then runs at most once per 2 s (`ARRIVE_FIRST_PASS_AT`,
`ARRIVE_REGROUP_EVERY_MS` in `ui/collection-scan.js`) and once more when the import ends, a generation token so a departed
collection's late events can't repaint the current view, and a registered entry
in the Tasks button. Full design: [async.md](async.md).

Clustering is two passes, and the shape matters — the first attempt chained each
frame to its immediate predecessor and fragmented a 678-frame concert into 251
stacks, because one twitchy frame severs a run permanently and a difference hash
on a dim stage is noisy enough for that to happen constantly.

1. Each frame gets a **signature**: a 64-bit difference hash (structure) plus a
   4×4 RGB grid (colour layout, which stays steady while the camera points at
   the same thing). Distance is `64 × (0.6·structure + 0.4·colour)`, kept on a
   0–64 scale so it reads in the same units as a plain Hamming threshold.
2. **Pass 1** grows runs, admitting a frame if it is within 12 of the run's
   *centroid* or within 6 of the previous frame (both were 22 before #580: stacks
   are to be very similar, and a drift used to chain up to the cap). Capture-time
   gap is a hard boundary.
3. **Pass 2** unions runs whose centroids look alike and that sit within four
   gaps of each other in time — this is what lets a grouping hold
   **non-consecutive** frames.

`examples/grouping_sweep.rs` reproduces the tuning sweep on a real folder. On
the oak-chorus concert (before #580, with one reach for centroid and neighbour):
threshold 12 → 229 groupings, 22 → 78 (the default then), 30 → 11.

Groupings render as stacks of prints. Scatter angles are seeded from the grouping
key via xorshift so a stack looks **identical on every render** rather than
reshuffling as you scroll; the top sheet sits at exactly 0°.

Users can name a stack (naming a draft **promotes it to a kept stack**), drag one
stack onto another to gather them, rubber-band or Shift-click (a range) and Ctrl-click
(toggle) frames in the drawer, carve the selected frames into a new stack, and drag a
frame out to unstack it. There is no checkbox and no split-at-a-frame gesture. Every
stack edit is one `stack.set` request (a membership write); stacks are stored as
entries and read when the collection opens, with no replay on a rescan. A dissolved
stack or a frame dragged out stays apart: grouping never re-stacks a photo the user
placed. (Merges and splits of *import events*, applied splits-before-merges since a
split can create the anchor a merge refers to, are the Import screen's; the
grouping merges and splits an older build stored are read-only migrated data.)

**The stack card** (#1107, JW 427-434): under the fan, a flag bar (picked, kept, rejected, undecided) and ONE line: the orientation icons, the stack's name, "(N photos)".
A muted stack mutes its pictures, bar and count, never its name. Pointing at the bar dims the pictures and lays the numbers over them (shortlisted, picked, kept,
rejected, undecided, hidden, orientation, time range; a 0 is left out; the "N photos" heading and the orientation go first when they do not fit). The fan is turned
0.6 as far as it was; Settings > Culling, "Stack fan: Wide" puts it back.

**Photo borders and the line under the photo** (#719, JW 2026-10-04, approved on a mockup): one rule for every photo tile (the stack
drawer, Winnow, preview-view, the grid's stack cards). The only colours come from the flag (JW 2026-10-18, #782): red (a rejected photo) and green (a picked photo), and gold
(`--accent`) only for the ACTIVE photo when it is unflagged; a plain photo has no border. The trophy has no colour of its own (its
icon on the line under the photo is its mark), and a selection shows by the wash and the width, not gold. A SELECTED photo or stack card and the ACTIVE photo (the focus cursor, the photo
preview-view shows, the open stack card) have a 2px border in their colour (#772, JW 2026-10-11: "selected or active images have a
thicker border"), a photo that is only flagged 1px; the widths are `--photo-border-w-flagged`, `-selected` and `-active`. A selected
photo or stack card also has, while MORE THAN ONE is selected (#805; one alone has its border only), a flat gold wash over its picture (`--select-wash`, an alpha, .32; 0 drops it; JW: "a wash. That's a
good idea"; the active photo has none unless it is also selected). Nothing thicker, no growth on hover, no outline, ring or shadow
besides it. There is always a 2px gap between the photo and its border, and the photo is inset 4px in its tile (the gap plus the
widest border), so nothing moves when a flag or the focus changes. A flagged photo is never gold. This replaced #610's
flag borders and #669's thick current-frame borders. Under each photo in the drawer, Winnow and preview-view is ONE line: the
file name on the left (ellipsized, red when rejected), then on the right the trophy and the pick or reject icon (14px; nothing for
an unflagged photo), so the names line up down a column. The overlay badges and the hover caption are gone; the quality badge
and the colour-label edge (#111) stay on the photo, and the grid's stack cards keep their own line.

**Selecting cards in the grid** (#717) follows the drawer's rules: a plain click selects one card and sets the anchor; Ctrl-click
toggles a card and moves the anchor; Shift-click adds every card from the anchor to the one clicked, in the order the grid shows
them (the flag filter and the sort count), either way round; Shift-click with no anchor is a plain click. The grid's right-click
menu has "Move N photos to a new collection…", N counting the photos inside the selected stacks (the drawer's frame menu has the
same action, one name prompt, one task); it sends `photo.collection.set` with the file names, and the names of the photos the
Filter hides, which stay. Stacks go along (#1178): a stack whose photos all move keeps its members, order, name and draft or kept
state; one whose shown photos all move keeps its name, and the hidden ones stay behind under it too (one left is a single); one
only some of the shown photos were taken from arrives unnamed, and the name stays. Undo and redo do the same in one step.

**Reordering the grid** (#131/#140): dragging a stack to the outer fifth of
another card, or into the gap beside it, shows an insertion bar and moves it
there; its middle still merges (`dropZoneAt`). Held over the middle of a stack of the other shape (all portrait onto all landscape, or the
reverse; a dragged photo counts too), a small tall-box-and-wide-box warning follows the pointer; the drop still works (#1097). A drop sends the collection's
whole new order as one undoable `stack.order.set` request, and the order persists
per collection. The grid shows placed elements by position, then never-placed
ones by capture time (new stacks are appended; JW), then photos grouping
hasn't reached yet. After a reorder, an edit stays where it happens: a stack
made from loose photos takes their place, a dissolved stack's photos take its
place. While the grouping scan is still running, a reorder is held in the UI
(per collection, re-applied to each partial) and sent when the scan finishes —
no entry is made for a photo grouping hasn't handled (JW).

**The drawer, in three levels (#705):** each level pushes the one before it to the
left and makes it smaller, so the biggest thing on screen is what you are looking
at. Level 1 is the collection. Opening a stack (level 2) shrinks every stack
card to half its width and half its height into the **stack column** down the
far left (two cards wide when that column is at most 22% of the Library view's
width, else one; it scrolls on its own and keeps the open stack in view) and the
drawer fades in to fill the rest, full height under the crumbs, its photos flying out of the clicked card to their tiles (#886);
its photos are at least 1.5 x a shrunk card tall at every size, or the drawer
scrolls. Opening a photo (level 3, a single click on a frame) turns the drawer
into the **frame column**: one column of frames, each a shrunk card wide, right
of the stack column, and preview-view takes the rest. Esc, Back, the crumb and
the mouse's side button undo one level with the motion reversed. The shrunk cards
stay drop targets for dragged frames and can be reordered and merged by drag; a
click on one switches stacks and keeps the level; a double click does the same as
a click (it never opens full-view of the cover). The collection is not blurred or
inert: the stack column scrolls and is a real drop target. Dragging a frame out
of the drawer onto another stack keeps the drawer open: the frame flies
(Solitaire-style arc-and-tumble, `fly-ghost`/`@keyframes fly-ghost`) to its
new home and the drawer's remaining on-screen frames slide to fill the gap
(a FLIP animation played only when actually visible, so a 1000-frame stack doesn't
animate what nobody can see). A focus cursor moves with the arrow keys
(Up/Down by a grid row); **P picks, X rejects, U clears, C pins the
collection's cover** — acting on the multi-selection when there is one
(cover excepted: it's a no-op on more than one), else the focused frame —
with green ⚑ / red ✕ badges, dimmed rejects, and persistence to the catalog +
XMP. Rubber-band drag-select (empty-space drag; shift adds; ctrl toggles one)
works here (individual frames) and on the collection grid (whole stacks, the
same selection the merge bar and drag-to-merge use) — wired once via
`document`-level delegation since both grids get replaced wholesale on every
render. Bindings live in a `KEYMAP` table in `library-base.js`, persisted to the
catalog (`keymap_get` and the `keymap.set` request) and rebound in Settings > Keyboard
(#110). An action holds a list of keys (#248): each key is a chip to press (replace) or cross out (never the last), and "Add another key" adds one; a key another action owns, or the action already has, is refused. Every key the app reacts to goes through `keyAction`: pick, reject, clear, the
next/prev/back keys in the drawer, Develop and Analysis, copy and paste settings, the crop
tool and the eyedropper (#258); the drawer's legend is built from the table. Esc / Back / the crumb / the mouse's side button return to
the collection (the last one needs a native `WM_XBUTTONUP` forward from
Develop's viewport — see `viewport_wndproc` — since that view's photo area
isn't part of the DOM at all); double-click or Enter opens Develop. Frames
drag into stacks from here too.

**On the collection grid itself** (drawer closed): P/X/U and a right-click menu
flag every frame in the selected cards, and rubber-band select spans stacks and
single photos together (`applyGridFlag`/`showGridMenu`/`paintGridFlags` — a card
shows ⚑/✕ for a single, pick/reject counts for a stack). Clicking a **single-image
card opens Develop directly** rather than an empty drawer; single photos are
deliberately not nameable. Collection/tile **dates come from EXIF capture time**
(`captured_range_under`), not mtime, so a copied folder no longer redates itself
(#60) — falling back to mtime until the metadata pass has run.

On collection open, two background passes (below-normal, incremental) read each
frame once and store it in the catalog: a **metadata pass** (`library_exif` →
camera/lens/ISO/shutter/focal/orientation/capture time) and an
**image-analysis pass** (`library_image_stats` → exposure/contrast/clipping/
chroma/colour balance from the preview). Both feed the auto-tags (#120) and the
MCP `photo_search`; neither blocks anything on screen.

The **assistant (MCP) surface** over the library now spans the cull cycle,
alongside `photo_search`/`collection_list`/`sheet_list`/`sheet_get`:
`frame_list` (enumerate a collection's frames with flag + camera-fact tags),
`frame_metrics_get` and `stack_rank_get` (per-frame quality, and a stack ordered
best-first — both reuse the library's existing `rank_score`/acceptability scoring,
@docs/design/best-of-stack.md; `frame_metrics_get` opens with a grade histogram),
and `frame_render` (export orientation-corrected, web-sized JPEGs from the raws
as the camera renders them, without Develop edits, never enlarged: a source
smaller than `long_edge` is written at its own size and named in the reply,
which also names the frames it wrote that have a stored Develop edit (any
slider, crop, straighten, flip or rotation off its default) as not applied;
with an optional `min_score` check). `sheet_get` shows a stack, chosen
frames, or a stride sample of a whole collection, capped and paged at 30 tiles. `collection_list` is paged too (`offset`, `limit`, default 200; the reply
gives the total and the next offset), can be limited to the folder imports go into or to the other, read-in-place folders (`place`: `all`, `library`, `overflow`), and leaves out a
folder in which every file the catalog knows failed to decode (counted in the reply; `show_undecodable` lists them) (#90). `photo_flag_set` is the first **write** — set/clear a
frame's pick/reject flag by sending the same `photo.flag.set` request the culling UI
sends, so it is recorded in the library history and undoable — and it carries an `Actor`/`SeqId` origin (attribution + an origin id that is only carried: it never chains writes or groups undo;
@docs/design/task-system.md §5). `stack_set` (make, change, rename or dissolve a stack)
lets an assistant reorganise stacks through the same `stack.set` and
`stack.name.set` requests, and `history_list` / `history_undo` / `history_redo` step the library
history (or, given a photo, its Develop history) — every assistant write lists
as "assistant" there. The assistant's `history_undo` / `history_redo` act only on its own step (a user step
that landed meanwhile is named in the reply and left alone, #379); `step`, the `history_list` id of the newest
step, is the deliberate way to reverse any step. All hosted in the running app (`app/src-tauri/src/mcp.rs`).

**Image quality** (Settings, between Develop and Export; #711): the **Demosaic** group, three checkboxes, all on by default. They choose
RCD instead of the standard demosaic (Malvar-He-Cutler) for the 100% view only: at 100% zoom and above in preview-view and
full-view (`rcd_preview_view`), in Develop (`rcd_develop`), and in full-size exports and larger (`rcd_export`). Thumbnails,
fit views and exports smaller than full size never change. A change takes effect on the next window build or export; an open
100% window in Develop is rebuilt at once. With every slider equal it looks as sharp as the standard method (measured through the real pipeline; the matched
sharpening that was fitted to the gate is off). See docs/architecture/pipeline.md.

**Developer mode** (Settings > Advanced, off by default; 2026-08-29) shows the
`<dev>` tab, the app's read-only view of the dev store that the Claude sessions
building Storylight share: the repo's todo list, claims on todos, status updates, the build lease and schema-number
claims. The dev tools themselves are **not served by the app**: they are the
standalone program `storylight-dev-mcp` (`crates/devtools`), registered in
`.mcp.json` as `storylight-dev`, so they work while the app is closed
(2026-09-05; docs/design/dev-mcp.md), with JW's rules enforced (CONTRIBUTING
section 2; a waiting build lease whose agent goes an hour without a dev-tool call
naming it ends `timed_out`). The data is a separate SQLite file,
`storylight-dev.sqlite` in the repo's `.git` folder, never the photo catalog.
The app's `devtools.rs` keeps the dev-mode setting (catalog `meta`) and the
tab's read; changing them in Settings also writes the builds-at-once and worktree-folder
settings into the store, where the program reads them.

With developer mode on, the event log also records what a "it locked up" report needs (#1099): each click, key and wheel and what it
hit, each screen change and, after 3 s, what it is still waiting for. **Ctrl+Shift+F12** (rebindable), or "Mark a freeze in the log" in
the palette, writes a marked snapshot. The log also names the three busiest other programs when they take most of the processor, and notes
a page that has been silent for 5 s. No photo, collection or file name, no on-screen text and nothing typed goes into these lines.

Its tables: `todos`, `sections` (a note per todo section), `claims` (they
give each todo its status), `status` updates, `leases` (build leases; none holds past its 20 min warm or
40 min cold cap, the tab shows them) and `lease_runs` (the command line and wall
time of each `lease-run`; #578),
`schema_claims`, `questions` (JW's open questions and his answers; #569),
`commands` and `stamps` (command timing, written by the app
in dev mode: one row per request and one per log event, stamped in unix seconds
with fractions; shown in the tab's Efficiency section,
docs/design/command-timing.md), and `meta` (the schema version and one-time markers).
**When a table or column is added to the dev store, the `<dev>` tab must show
it** (`meta` excepted: internal plumbing, though the tab does show the schema
version) (JW, 2026-08-30: "document that as we add to
dev-store, we should expose the data in the new tab."): add it to `overview`
in `devtools.rs`, to `ui/devboard.js`, and to the dev checks in
`tools/ui-smoke`. The tab is read-only and appears only in dev mode.

**Removing photos (#859).** The grid's and the drawer's right-click menus have a Remove group, and the palette has `/remove` and `/delete` (a photo
or `.`); all of them ask in one confirmation dialog first (`ui/removal.js`: the count, the folder, the thumbnails, HDR-merge and RAW+JPEG callouts,
Cancel the default). *Remove from Storylight* (`photo.remove.run`, `commands/photo_remove.rs`, `crates/catalog/src/remove.rs`) leaves the files alone:
the photo's rows, edit, flags, scores, shortlist entry and stack place go, the photo goes on the collection's `excluded` list (schema v34, with skip
triggers on `photos` and `develop_edits`), so the scan, the sidecar sync and every background reader leave it out; one undo step puts it all back.
Only an explicit import or an HDR merge registering its output takes a file off the list. Settings > Organize > Removed from Storylight lists them
(`photo.removed.list`); *Bring back* (`photo.restore.run`, `Catalog::bring_back`) takes them off the list and reads their `.xmp` sidecars again
forced (the row's freshness and the folder's seed gate ignored for exactly those files), so the pick, label, caption and edit come back; it is not an
undo step. *Delete from disk* (`photo.delete.run`, `commands/photo_delete.rs`) moves the files and their sidecars at once into
`<library root>\.storylight-deleted\<time>\<the collection's place>` (a dot folder, so the walk never sees it), one undo step (undo moves them back;
a taken name or a file already binned refuses and says so); thirty minutes later, when Storylight closes, or at the next start the held files go to the
Windows Recycle Bin, and the folder is cleared with `remove_dir` only, so Storylight never deletes a file for good. Neither command has an agent tool.

**Auto Texture (#749).** Auto (`develop.auto.run`) also decides how much Texture each place of a photo wants and puts it on the photo as a mask named "Auto Texture" in the same one history change as the eight sliders
(`commands/auto_texture.rs`, the pure rule in `crates/pipeline/src/auto_texture.rs`, the plan and its numbers in docs/design/auto-texture.md). The amount per place is where x veto x cap: the in-focus plane (sharp cells; the ADE20K region when sharpness covers
most of the frame and nothing was detected: grass, plants, trees, rock and mountain on, building, wall, sky, road and water off), a frame-wide noise model read per tile (`1 - smoothstep(9, 13, sigma)` on the app's own render: blatant sensor noise only; a busy picture is not detected), and the halo cap (renders at +100/+150/+200). It is a stored raster
(the amount over 500, in the catalog's `mask_rasters` like an AI mask) with a Texture local of +500 on an ordinary raster mask (id `auto-texture`), so the Masks list, the eye, the heat map and undo work on it; the global Texture slider is untouched.
A second Auto run replaces it, Auto's Strength sets its Amount, a photo with 8 masks is skipped (its reply says so), and it is on unless a request says `texture: false` (2883; Auto on import never runs it). With a subject (the largest person or animal and any face) the Texture is full inside its box and the weight halved outside; the where-weight's floor is 0.5. The depth match is not in (a new model waits for JW); the thresholds are provisional until JW looks at the app's renders.

**The record of Auto's runs (#864).** While Settings > Develop > 'Store data to train Auto' is on (the default), every real run of Auto (the Auto fix buttons, the Utilities menu, Claude's `develop_auto_run`, Auto on import; a dry run writes nothing) keeps one row per photo in the catalog's `auto_runs` (schema v35, `commands/auto.rs` `run_rows`): the photo's key (the one the develop settings use, so it follows a moved folder), the time, `auto::VERSION` (bumped with Auto's constants; a test fails until it is), the `source`, the parts it ran with (`options`: sliders, texture, pooled), the strength, the proposal at full strength, the photo's own reading and what Auto Texture decided (its numbers, or `skipped` and why). Rows are written after the change commits and are not in the history: an undo of Auto leaves its row, because that undo is part of the signal; what the user ends with is not copied, the photo's own edit is read at training time. A failure to write a row never fails Auto. Off stops new rows and keeps the old ones until Settings' 'Delete stored runs' (it asks "Delete N stored Auto runs? This can't be undone."). `auto.runs.list { limit?, path? }` (read only) and `auto.runs.remove` are the two topics. Local only; nothing is sent anywhere. **The Auto button and card (#869, #864 slice 2).** Develop has an Auto split button above the first slider group on every tab with sliders (not Info or Masks): a click runs Auto on the open photo, the arrow opens the card (`#card-develop-auto`, `ui/develop.js` `renderAutoBar`): a box each for Exposure, Tone (Contrast, Highlights, Shadows, Whites, Blacks), Colour (Vibrance, Saturation) and Texture (the Auto Texture mask), and the Strength of the next run. The boxes are ONE saved choice (`view.prefs.autoParts`, browser storage key `autoParts`, `ui/vibes.js`) read by every way into Auto: this button, the stack drawer's Auto fix and the Utilities rows. A part that is off leaves its sliders or its mask exactly as they are (`develop.auto.run` takes `parts: { exposure, tone, colour }`, each on when left out, and `texture`); the proposal kept with the photo and the record hold only what ran, and `auto_runs.options` is what the run had on, as it was. Still one history step. With every box off the button is off ("Nothing chosen in Auto") and the request is refused. Texture starts off in the card (`AUTO_PARTS_DEFAULT`) until the #749 re-rule's default flips. There is no method choice: an ML Auto, if one is ever built, goes at the top of the card.

### Develop (`crates/pipeline`, `ui/develop.js`)

The Phase 0 walking skeleton, now proven: a native Win32 child window inside the
Tauri window, rendered by wgpu on a DX12 swapchain, positioned from the web UI
via a `ResizeObserver`.

**Measured** (2026-08-23, CONTRIBUTING section 6b): a slider-drag render ~3 ms, a viewport move + resize + render ~4.5 ms, against a 50 ms target.

Two traps worth knowing:

- WebView2 hosts its own child HWND covering the client area. Ours must be
  raised with `SetWindowPos(HWND_TOP)` on every move or the page paints over the
  GPU surface — the symptom is a viewport that stays background-coloured while
  every command reports success.
- EXIF orientation is applied **in the shader** by swizzling UVs, so rotation is
  free. The import grid can't do that (it makes real thumbnails) and rotates
  pixels instead.

**Colour management** (2026-08-15). The pipeline applies the camera's own
measured colour profile, choosing between its tungsten and daylight
characterisations by the light each photo was shot under; before this, raw
camera RGB was displayed as though it were already sRGB. Adobe `.dcp` profiles
are readable too, taste included (tone curve, hue/saturation map, look table),
and a dropdown above the Develop sliders picks between the camera's own profile
and whichever Adobe profiles are installed for that body. Applied in the
demosaic, so the blur pyramid and histogram see corrected colour; GPU and CPU
agree to within f16 rounding. Verified on a Canon R5 (CR3) and a 5D Mark III
(CR2), on one GPU. Design and decisions: @docs/design/color-profiles.md.

**Non-raw files** (JPEG, TIFF, PNG) open in Develop too, and go through the
same open as a raw: `open_decode` takes the decode the wanted list already
holds, or waits for a worker to make it (`Viewport::decode_rgb_image`, on the
same workers as a raw), and the list decodes the neighbours ahead. The
`image` crate decodes it to sRGB pixels as stored, 8 bits a channel, or 16 for
a 16-bit TIFF/PNG, so a smooth gradient pushed hard in Develop does not band (a
float TIFF is clamped to 0..1; embedded colour profiles are ignored, every
non-raw is taken as sRGB). A file that would decode to over a gigabyte is
refused from its header, and the codecs decode under a finite allocation limit
(half as much again), so a poisoned profile or strip cannot make them allocate
without end. A file with a side longer than the GPU's texture limit
(`Viewport::max_texture_side`, 16384 on DX12) is shrunk to it before the
upload, keeping its shape; the stats line at the foot of the Develop panel then
says "shown at 16384 px, the GPU limit", and the crop's full size stays the
file's own. A raw wider than the limit is refused (`Open failed: … is too wide
for this GPU`), since a Bayer plane can't be resampled. Either way the viewport
stays usable: every texture an open makes is allocated under an error scope, so
a GPU that refuses one fails that open, not the device. The EXIF orientation is
read the way the grid reads it (`ingest::orientation_of`; rawler reads none
from a JPEG) and travels with the pixels, so the shader turns the picture and a
portrait phone photo is upright.

The render thread then (`Viewport::load_decoded_image`) uploads the pixels as
stored, a band of rows at a time (as Rgba8Uint, or Rgba16Uint for 16-bit, so no
optional GPU feature is needed), and a small compute pass (`convert.wgsl`)
writes each band into mip 0 of the working image as linear light in f16,
applying the sRGB curve itself at either depth. From there the file uses the
same mip chain, display shader and histogram as a raw. The log's
`image convert + upload` line is the time to allocate the working image and
submit that upload and convert (about 100 ms for a 45 MP JPEG on an RTX 2060,
about 130 ms for a 16-bit file; the allocation is about 40 ms of it). The GPU
finishes behind it, and the wait for that is in the `blur pyramid (mipgen)`
line. `decode` is the decode. The raw-only stages (white balance from the
sensor data, the camera colour profile) don't apply, so the profile picker has
nothing to offer; exposure, tone, contrast, clarity and the rest do. A failed
open logs its full error chain (`open_image <file> failed: …`) as well as
returning it to the UI. The EXIF pass reads raws only, so a non-raw has no
stored dimensions.

The decode store (`DecodeStore`, decodes.rs) holds a raw's Bayer plane (~93 MB at
45 MP) or a non-raw's pixels (4 bytes a pixel, 180 MB at 45 MP; 8 bytes, 360 MB,
for a 16-bit file) and is bounded by bytes, not by frames: 40% of the memory
that would be free if the store were empty (what the health monitor last saw
available, plus what the store holds), worked out again whenever the list is,
never on a timer, so it shrinks when you move and not while you look. When the
store is over its budget the decodes the list ranks last go first (the farthest
from the open photo, the one behind before the one ahead at the same distance),
never the open photo. Leaving Develop drops the budget to the open photo alone.

The Basic panel runs white balance, exposure, highlights/shadows/whites/blacks,
contrast, a four-region parametric tone curve, vibrance/saturation and vignette
— all per-pixel — plus Texture/Clarity/Dehaze/Encrisp, which sample a
real GPU blur pyramid (`load_image` box-downsamples the working image into a
mip chain after demosaic; the display shader reads it via `textureSampleLevel`
at a nonzero LOD as a local-contrast reference) rather than a per-pixel fake.
Dehaze applies one rule to every pixel (positive: deepens tones below scene
white and lifts saturation, no tone is pushed to zero; negative: blends toward a
veil colour); Encrisp is a second, adaptive dehaze in the same spirit as the dark-channel prior (He, Sun
& Tang) — it estimates transmission per pixel from the blur pyramid, so a hazy
patch of the frame gets more correction than a clear patch right next to it,
without a fixed global setting.
**Zoom (2026-08-23, untried in the app):** double-click the photo to zoom
2× there, up to 8×. The zoomed view is the **easel**; the zoomed-out levels are
**context** panes in a 20% strip (top for landscape, left for portrait), each
outlining the next level. Drag the easel to pan. Click a context pane to make
it the current one: the deeper panes go and the easel shows what it outlines;
click the current one to re-centre the easel there (JW, 2026-08-30). Mouse
Back zooms out one level, and every pane shows its piece's size in output pixels
in a band underneath (drawn by the shader's 5×7 font). A pane that enlarges
the half-res working image shows a **full-resolution** demosaic of its area
instead (2026-08-23, untried in the app; @docs/architecture/pipeline.md "Full
resolution on demand"). Params are now fifteen vec4s (the last four are the
size label, its band, the full-resolution window and sharpening). A collapsed **Crop & rotate** section adds straighten, a crop tool
with aspect locks and composition guides, quarter-turns and flips; the crop
rect lives in display space and Rust shrinks it so a straightened frame stays
inside the image (`PipelineParams::effective_crop`). The panel (`ui/develop.js`)
is data-driven, and since 2026-08-23 it is grouped behind a **nav directly under
the histogram — Info · Color · Shape · Light · Detail · Masks · Remove · Other** (JW's order),
plus a ninth button, **Art filters** (#1145, three rows of three), which is not a group: it opens a screen over the
whole window (`ui/art-filters.js`) with a square per filter, the open photo with that filter on it, drawn by
Develop's own engine one render message at a time (#1144); a picked square gets a bottom-centre panel with Strength
and Apply (one `develop.artfilter.run`, one undo step); the photo is not touched before Apply,
one group at a time, with the choice remembered in `localStorage`. A group holds
one or more of the old collapsible sections, which keep their per-section and
double-click-per-slider reset; `DEVELOP_TABS` and each section's `tab` decide
what lives where. Info is cards rather than sliders: the Info card (filename,
the path back, the crop diagram) and, since 2026-08-23, a **Technical** card —
camera, lens, focal length, aperture, shutter, ISO, exposure compensation, mode,
metering, flash, white balance, distance, pixel size, file, serial, GPS,
artist/copyright, only the rows the file has (`capture::read_shot_info`, read
live from the raw's header via `photo_shot_info`; raws only). Its row order
is set in **Settings → Develop** (↑/↓ per field, Reset to default; applies at
once); JW's default is ISO, aperture, shutter, focal length, lens, size, exposure
compensation, white balance, then the rest. Kept in `localStorage`
(`sl.techCard.order`), not the catalog — a display preference of this machine. The colour-profile picker sits in Color because it
changes the picture the sliders act on. Labels use plain language with the
Lightroom term as a tooltip ("Effects" -> "Vignette"). Detail holds
Texture / Clarity / Dehaze / Encrisp, **Noise reduction** (Luminance / Color,
2026-08-29) and **Sharpening** (Amount / Radius / Masking, 2026-08-23), in
Lightroom's units and untried in the app. They default to Lightroom's raw
settings (Sharpening 40, Color 25, Luminance 0) on a raw and 0 on a
JPEG/TIFF/PNG, and were matched to a Lightroom export
(@docs/architecture/pipeline.md "Calibrated against Lightroom"); `per_file` in
main.rs, and in develop.js the rows with `rawDef`, whose defaults
`setRawDefaults` sets per photo (from the extension as the photo changes,
then from `is_raw` in the open reply).
Edits persist per photo: saved to the catalog on slider release (debounced),
applied before the first paint on reopen, and mirrored to the photo's XMP
sidecar ~2 s later. Ctrl+Z / Ctrl+Shift+Z (or Ctrl+Y) undo/redo one slider
drag or reset action at a time. Develop keeps ONE history per photo, persisted
in the catalog's `history` table (scope `image:<path>`), so it survives leaving
the photo and restarting the app. Each gesture records only the settings it
changed, so the colour profile (saved without an undo step) is never reverted by
an undo. The MCP tools `history_list`, `history_undo` and `history_redo` (with
`collection_id` + `filename`) step the same history. Design:
@docs/design/messaging.md. Sliders use a power-curve position
mapping, not a linear one: fine control near the default, coarse near the
extremes. It is applied when a slider's default sits at the centre of a
symmetric range (gamma 1.32: the middle half of the travel reaches about 40% of
the range) or at one edge of a one-sided one (gamma 2).

Opening an image from a grouping keeps a back-link: `← grouping`, `‹ n of m ›`,
arrow keys to step, Esc to return. Develop is entered this way, or from a
Home filler tile: a photo on its own, with a one-frame context (no arrows, Esc
returns to Home). There is no standalone file picker into Develop.

Opening a photo splits into `Viewport::decode_raw` (the ~800 ms CPU raw decode,
`Send`, so it can run off-thread) and `load_decoded` (the ~60 ms GPU upload); a
non-raw splits the same way into `decode_rgb_image` and `load_decoded_image`.
**The wanted list** (decodes.rs, @docs/design/wanted-list-decodes.md): the UI
reports where Develop is (`attention/set`: the open photo, its stack, where it
sits in it) and every open sets the same position. `next_to_decode` turns the
position and what is already decoded into the photos worth decoding, best first:
the open photo, then +1, -1, +2, -2, then two ahead for every one behind, as far
as the memory budget goes. `DecodePool` recomputes that list whenever the
position changes and whenever a decode finishes, and runs it on up to three
worker threads (fewer when the processor is busy: cores and the health
monitor's processor score), the open photo first at normal priority and the
photos beyond +-1 one below normal. A decode that fell off the list is
cancelled at its next stop point (between stages, between 10 MB chunks of the
file read; `CancelFlag`) and publishes nothing; it holds its worker until it
returns, which for a mapped read is the end of the decompress. A decode an open
is waiting for starts at once even then, on one decode over the worker count
(never two: while that place is held the newest open waits for a decode to
end). `open_image` awaits only the open photo's decode (a store hit at once),
so arrow-stepping through a stack is
near-instant (~30–60 ms) instead of paying the full decode each time; a cold
jump to an un-neighboured frame still pays ~800 ms. The open photo is read the
way rawler maps the file (no read stop point); every other entry is read in
chunks (for a CR3 only the bytes the decode touches).
(An earlier "show the embedded preview first" open was tried and reverted — the
camera JPEG differs in colour and crop from our render, so it popped and shifted
on swap; the viewport preview mechanism it added is left dormant for a future
our-render preview.)

A 256-bucket RGB+luma histogram sits above the sliders, computed by a GPU
compute pass (`histogram.wgsl`) sharing the exact colour-grading math the
display shader paints — both are built by concatenating
`pipeline_common.wgsl` onto the shader-specific entry point at shader-module
build time (see `Viewport::new`/`HistogramPass::new` in `crates/pipeline/src/lib.rs`), so the
histogram can never drift from what's on screen. It skips the vignette and
orientation/letterboxing (position-dependent, not part of the tonal edit).
Refreshed once immediately on open, then debounced ~150 ms after slider
changes settle — separately from `set_params`'s per-drag-tick render, since a
GPU readback is too costly to do on every frame of a drag.

### Analysis (`crates/library/src/presenter.rs`, `ui/analysis.js`)

A header tab beside Develop that lists every value Storylight measures or
derives about the open photo, graded or not, as `name | value (unit) | grade`
in collapsible sections. The photo is the one Develop has open
(`developContext`; the arrow keys step the same stack) shown as a plain 1024 px
thumbnail, and the panel reuses Develop's card styling. Going back to Develop
opens the frame Analysis stepped to.

The report is built in Rust: `FrameFacts` gathers one frame once (the
`analysis::measure` record, the rank sub-scores, the issues, the derived tags,
and the catalog's flag, label, EXIF facts and decode error through
`Catalog::photo_record`), and each `SectionPresenter` (`id`, `title`,
`applies`, `present`) turns it into a `Section` of `Row`s. The UI draws the
report without knowing any section, so a new section or row is a change to
`presenter.rs` only. Sections today: Tags, Light (the exposure score,
brightness, highlights blown, shadows clipped, contrast; a collapsed Details),
Detail, Colour, People and faces, Person and Face
(only when one was detected), Shot, In your library, Quality summary. The command
is `photo_analysis(path)` (async); the same report is the MCP tool
`frame_analysis_get`. A value nothing grades, or that could not be measured,
shows a dash. A row's value is a number with a unit, text, or a list of tags
(`Value::Tags`, a JSON array), which the view draws as chips.

**Tags** (`crates/library/src/tags.rs`), first in the report: every search
tag the frame has, one row per kind, each row's tooltip saying where the kind
comes from: Camera facts (`tags_from_exif` on the catalog's stored EXIF),
Develop state (`tags_from_stats` on the catalog's stored image stats, not the
analysis record's, because that is what search reads), People and faces
(`subjects::tags_of` on the analysis record's detections) and Objects and
animals (`subjects::object_tags_of`, same record). A kind with no
tags shows a dash. `FrameTags::of` is the one derivation: `photo_search`,
`frame_list` and `capture_time_list` reach it through `FrameTags::stored`
(the MCP server's `tags_for`), and the report calls it with the same stored
inputs, so the report and search can't disagree about a frame (tested in
mcp.rs). The analysis record is keyed by the path's lowercased canonical key,
so search's catalog spelling and the chores' on-disk spelling find the same
record. The tags appear nowhere else in the report. Clicking a tag to search
by it is not built.

**Hand scores** (#710, `photo.score.set`, `crates/catalog` `score_edits`, schema v25): the keys 0 to 4 score the photos P and X
act on (the drawer, preview-view, full-view, Develop, and the grid on whole stacks and single photos; the same setting as P and
X decides whether the cursor moves on, #701), `/rescore 1.24` (or `/rescore . 1.24`) scores to a decimal, `/rescore auto`
clears, and a value outside 0 to 4.3 or not a number is refused in the palette with the range. A hand score replaces both of
a photo's measured scores (the quality badge and the best-of-stack rank), is never overwritten by re-measuring, and lives in
the catalog only (`Op::SetScore`, field `score` in `last_change`, one undo step per key press or command). The badge shows it
at any value with a pencil. A rejected photo can never take a stack's trophy or automatic cover (the rule is in
`best-of-stack.md`). Claude has `photo_score_set` (`dry_run`), and `frame_metrics_get` and `stack_rank_get` show `1.24 (yours)`.

**Hand corrections** (#691, `photo.tag.set`, `crates/catalog` `tag_edits`, schema v23): no tag is stored, so a
correction is a short stored list per photo, `add` or `remove` per tag, applied on top of the derivation inside
`FrameTags::stored` (`FrameTags::corrected`), which is why search, the listings and the Tags card all follow it and why
re-measuring (stats, detector) never loses it. A word goes to the kind that owns it (a problem word to Problems, `person`
to People, a look or camera word to its kind), else to Objects; an animal class brings `animal` as the detector does, and
the last one leaving takes a derived `animal` with it. Removing a tag the analysis gave keeps it on the card, faded and
struck through (click to restore); a hand-added tag has a pencil. A tag the photo already has is not stored as an addition.
One request on any number of photos is one undo step (`Op::SetTag`, field `tags` in `last_change`). The Tags card has a
cross on each chip and a "+" chip; the palette has `/tag` and `/untag` (several words separated by commas); Claude has
`photo_tag_set` with `dry_run`, and `frame_list` marks `bird (yours)` and `removed: bear`. Corrections live in the
catalog only: nothing goes to the XMP sidecar (keywords wait for SPEC L-5.3). Not built: searching tags from the palette.

**Light** (it was Light and Tone until JW's "yes merge", 2026-10-03, #679; JW, 2026-08-30: he wants to see the tone measurements, and "yes
consistent please": one brightness and contrast measurement, shown once):
the one tone measurement, `tone::measure` on the frame's 320 px thumbnail (the
grid's), which the develop-state tags, the rank's exposure, contrast and colour
grades and this view all read, so every brightness and contrast number in the
app agrees. Each row has its unit, the grade the rubric (`rubric/tone.rs`)
judges from it, and names the tag that reads it: clipped highlights and
clipped shadows (% of frame, luma 251+ and 4 or less: tags `blown-highlights`
and `crushed-blacks` at 5%) and mean brightness (of 255: `underexposed` below
60, `overexposed` above 195) all show the exposure grade they are judged
together for; brightness spread (95th minus 5th percentile, of 255) shows the
contrast grade, and tags `flat` below 123 and `high-contrast` above 226 (#193:
one contrast number); brightness deviation (standard deviation, ungraded, tags
nothing) is the other contrast measure; bright and
dark area (`high-key`, `low-key` above 60%); colourfulness (Hasler-Susstrunk
index) the colour grade, now shown in Colour. Colour shows the rest of the same measurement
(saturation, mean red, green and blue, the cast). Each value is shown once: the
rank's contrast and colour sub-scores are those grades over four, so they have
no rows of their own. Light's main rows are the rank's exposure ("Exposure
score (rank)": the exposure grade capped by blown area and the light on the
person), Brightness, Highlights blown, Largest blown region, Shadows clipped
and Contrast; Details (collapsed) holds the rest. A record measured the old way
(the 512 px stats image) shows dashes in Light's thumbnail rows and Colour until a pass measures it again from the
thumbnail (opening Analysis on the frame does).

Not built, so not shown: light by zone, "percentage sharp" (waits on the focus
map, TODO #164), and subjects other than people (buildings, animals).

**People and faces** (`crates/library/src/subjects.rs`, models through
`crates/vision`; JW's ruling 2026-08-29 on the trial in
@docs/design/person-detection-trial.md). In the analysis decode the preview is
shrunk once to 1280 px and turned upright; YuNet (faces, 0.6) and, when its
model is installed, RT-DETRv2 r18 (people, confidence 0.4, 0.6 for a box
under 1% of the frame) run on it on the CPU. A tiled YuNet pass (640 px tiles
of the 1280 px copy, faces kept from 0.8) runs when a person is found and no
face, or, without the person model, whenever no face is found
(`subjects::TileTrigger`). When the eye models are installed, each face 64 px
or taller (the 20 largest, #713) gets MediaPipe Face Mesh V2 on a 256 px crop turned
so the eyes are level, then Blendshape V2: blink and look-down per eye, the
lid opening, and the mesh's confidence (@docs/design/eye-state-trial.md).
Which models run is `subjects::ModelSet`: YuNet is required, RT-DETR and the
eye pair are optional, each adding only what it measures
(`STORYLIGHT_PERSON_DETECTOR=off` leaves RT-DETR out even when installed). Measured inside the
boxes: each person's blown and near-white area (as a share of the box); each
face's brightness (0-255), its light against the rest of the frame, the spread
of light across it, left against right and top against bottom (all in stops),
its sharpness (the frame's Laplacian measure at the 1000 px grid's scale) and
its five landmarks. Stored as the record's optional `subjects` field with the
models' sha256 and a rules version (no `ANALYSIS_VERSION` bump; a record
without it, or from other models, is decoded once more when a chore reaches
it). The rubrics (`rubric/subject.rs`, `rubric/face.rs`) judge the most
confident person and the largest confident face (0.75, at least 4% of the
frame's height) and give the issues `subject-blown`, `face-dark`,
`face-bright`, `face-darker-than-background`, `face-uneven-light` (all also
cap the rank's exposure sub-score, like blown), `face-soft` and
`eyes-closed` (the more-closed eye's blink over 0.5, judged only when Face
Mesh is 0.5 sure of the face). In the
rank, the judged face's sharpness replaces the whole frame's
(`rubric::face::FaceSharpnessRank`) and the eyes' grade caps it: of every
counting face in a group (at least half the largest's height), with the
weight `min(1, 4 * blinks / faces read)` (#174: up to four faces a blink on
any is the whole penalty, with more each costs less; the issue says how many
of the faces blinked). Lowered lids
are told apart by the burst (`rubric::face::burst_at`): the collection's
quality pass (`library_quality`, a job per photo on the work queue, #45 Phase B
slice B2) and MCP `stack_rank_get` judge each stack's frames
with their capture times, and lids lowered for 3 frames in a row or more
(each within a second of the last) are a held pose, not penalised, while a
shorter run beside open eyes is a blink. A frame in no stack or with no
neighbours, and every single-frame view (Analysis, `frame_metrics_get`,
`frame_issues`), is judged alone: lowered lids on a head bowed 8 degrees or
more (`Eyes.pitch`) look down, otherwise they are closed. A frame with
nobody, or a person and no judged face, or not measured, or measured without
the person or eye models, is not penalised. Tags `person`, `people` (2+),
`face` and `no-people` come from the record for `photo_search`, and show in
the report's Tags section; without the person model a frame gets only `face`
(no people tags, not `no-people`). The same RT-DETR run scores all 80 COCO
classes, and 27 are kept (`rtdetr::OBJECT_CLASSES`, JW 2026-09-05, todo #512):
ten animals (bird, cat, dog, horse, sheep, cow, elephant, bear, zebra, giraffe),
each tagged `animal` plus its class, and bicycle, car, motorbike, aeroplane,
train, truck, boat, tie, frisbee, skis, snowboard, sports-ball, kite,
skateboard, surfboard, wine-glass and book under their own names. A query
counts once, for its best class, from `subjects::ANIMAL_THRESHOLD` (0.5) or,
for the other classes, `THING_THRESHOLD` (0.75), first guesses from a sample of
Safari, ceremony and Pisgah frames (`examples/objects_probe.rs`). Spread-wing
butterflies come out as bird, kite, frisbee or surfboard.
They add no model time. There is no butterfly or other insect in COCO. Rules
version 3 re-measures every frame once. The view's "Show people
and faces" tick box draws the boxes and landmarks over the photo (the report's
`overlay`). The models are found by `subjects::models_dir`: `STORYLIGHT_MODELS`,
else a `models` folder next to the exe or any folder above it that holds
YuNet (a dev build in
`<repo>\target\debug` finds `<repo>\models`, filled by
`crates\vision\fetch-models.ps1`). Without them the People and faces section
says "detector not available" and why, and no pass decodes for them. How a
release finds them (bundled small tier, download) is not decided.

**Blown area** (`crates/library/src/blown.rs`): `ImageStats.clip_high` is one
whole-frame fraction (luma >= 251, on the thumbnail) and only tags
`blown-highlights` at 5%. `BlownArea` adds the near-white fraction (luma >=
235) and the largest 4-connected blown and near-white regions, measured with
the same white line on a 512 px copy of the camera's embedded preview (not the
raw) in the analysis decode. It is an
optional field of the analysis record; `ANALYSIS_VERSION` did not change, so a
record without it is not out of date, it is filled in by the next chore that
reaches the frame (the standard chores ask for it with sharpness and stats: one
more decode, once per frame, when a collection first opens after this change).
It **counts toward the score** (JW, 2026-08-29): the blown-area rubrics
(`crates/library/src/rubric/blown.rs`) give a "blown" issue in `frame_issues`
(so acceptability is the weakest of soft and blown) and cap the rank's exposure
sub-score. A frame without the measurement is not penalised.

**Blown area in the raw** (`crates/library/src/rawclip.rs`, `rawcheck.rs`; JW,
2026-08-30: "use raw if present otherwise jpg"). The camera's JPEG clips before
the sensor, so the preview's blown area can condemn a frame that still has
headroom in the raw. `rawclip::count_clipped` counts the photosites at 99.5% of
the white level or more on the raw's sensor plane (`rawler::decode_file`, no
demosaic, over the crop area), per CFA channel (R, G1, G2, B) and per 2x2 quad:
**all** (every channel clipped: white with nothing to recover, what the rubric
scores as blown) and **any** (at least one, usually green: reported, not
scored, because highlight reconstruction rebuilds it from the other two), with
the largest connected region of each on a 512 x 512 cell grid. Stored in the
analysis record as the optional `raw_blown` (no `ANALYSIS_VERSION` bump):
`measured` (this frame's own count), `inferred_clean` (from a named sibling),
`likely_clipped` (from a named sibling; still judged on its preview) or
`unavailable` (a JPEG, TIFF, DNG or other non-Bayer raw, or one rawler refuses:
the preview is used, no error). `rawcheck::blown_for_scoring` picks what the
issue, the rank's exposure cap and the Analysis rows use: the raw's when there
is one, else the preview's, with its source, which the view's "Judged on" row,
the row names ("(raw)", "(inferred from X)", "(preview)") and the issue text
show. The raw numbers come from two places:

- **The raw check chore** (`raw_check_collection`, started when the quality pass
  ends (`work.rs`) after it scores a collection, one per collection at a time, the
  `rawcheck` task): only frames the preview flags (blown grade under 4); a
  preview-clean frame is taken as raw-clean and never decoded. Per stack
  (from the catalog) and per run at the same exposure (EV at ISO 100 from the
  stored EXIF, within a third of a stop, so a bracket's frames are never mixed;
  a frame without EXIF is on its own), the worst preview is checked first. A
  clean raw makes every sibling with no more blown in its preview (total and
  largest patch) `inferred_clean`; a clipped one makes siblings whose preview
  grade is within 0.5 of it `likely_clipped`, and those are checked last.
  Lowest priority: it decodes one frame at a time on its own one-thread,
  lowest-priority pool (`raw_check_pool`; several rawler decodes at once were
  slower in total on this machine, see DECISIONS 2026-08-30) and waits before
  each while a grouping scan or any other analysis chore runs
  (`wait_for_other_work`). After each round it publishes
  `quality/stale`, and `drawer-layout.js` re-reads the open collection's scores.
- **Develop**: every raw `decode_raw` produces (an open or a wanted-list decode) is
  offered to `library_cmds::offer_raw_clip`, which counts it on its own
  below-normal thread and stores it as `measured` (tens of ms against the
  ~1.1 s decode). Send and forget over a one-slot channel: when it is busy the
  frame is dropped (the chore checks it later if it needs to), so no open or
  render waits.

Every grade the
Analysis view shows comes from a rubric (`crates/library/src/rubric`): a rubric
takes a value with its unit and returns a 0-4 score, and holds no measurement. The
exposure, contrast, colour and sharpness-ramp sub-scores (`rubric/tone.rs`,
`rubric/sharpness.rs`) live there too; the A-F letter (`Score::letter`, also
used by the MCP tools) reads the one shared rule in `crates/grade`, which the
system-health metrics use as well. `tone::measure` returns the raw numbers
(`ImageStats`: clipped shares, mean, spread and deviation of brightness, bright
and dark area, saturation, colourfulness, channel means), and the analysis
record stores **those**, not scores (JW, 2026-08-30), in its `stats` field,
judged through `rubric/tone.rs` on every read (`Measured::tone_scores`), so a
rubric change applies to every frame at once with no decode. The catalog's
`stats_json` holds the same measurement (the image-stats pass copies it from
the record), for tag search. The measurement carries its own version
(`tone::STATS_VERSION`, the `v` field); `ANALYSIS_VERSION` did not change, so
sharpness, blown area and subjects are kept. A measurement without the current
version (the 512 px stats image every record and catalog row held before
2026-08-30) is measured again by the next pass that wants stats (the standard
chores, the rank, the Analysis view) from the cached 320 px thumbnail, with no
decode (about 2 ms a frame); only a frame with no cached thumbnail is decoded
for it, once. The image-stats pass re-stores every catalog row that isn't
current. Until then the old stats still give tags, and a record's old stored
`tone` scores still give the rank; they are a fallback for a frame whose
thumbnail can't be read or made at that moment (a file locked by another
program).

## State on disk

| What | Where |
|---|---|
| Everything persistent (names, merges, splits, imports, flags, stacks, recents, settings, develop edits, **per-photo camera info (EXIF) + develop-state analysis**) | `%APPDATA%\Storylight\catalog.slcat` (WAL SQLite; see docs/architecture/data.md) |
| Flags + develop edits, mirrored for interop/recovery | `IMG_1234.xmp` sidecars next to each raw |
| Thumbnail cache (capped at 2 GiB, trimmed oldest first down to 80% once per launch, with the analysis records and the rendered pictures, by three background chores in the Tasks panel: #91, #499) | `%LOCALAPPDATA%\Storylight\thumbs\<blake3>.jpg` |
| Per-frame analysis (sharpness, the tone measurement `stats` that the develop-state tags and the rank read, blown area in the preview and the raw, people and faces: measurements only, scored on read) | `%LOCALAPPDATA%\Storylight\analysis\<hash>.json` (the older `sharpness\<hash>.txt` is still read for frames measured before it) |
| Catalog backups | `%APPDATA%\Storylight\catalog-backups\catalog-<yyyy-mm-dd-hhmmss>-<exit|startup|pre-vN>.slcat` (see below) |
| Breadcrumb / label defaults | `media-resources.json`, `label-defaults.json` in `%APPDATA%\Storylight` |


**Catalog backups (#88).** A backup is a plain copy of the whole catalog (`VACUUM INTO`, with the write-ahead log folded in), checked
before it is kept, in `%APPDATA%\Storylight\catalog-backups\`, named `catalog-<yyyy-mm-dd-hhmmss>-<why>.slcat` (local time). `exit` is taken on
a clean exit, after the final sidecar flush and while the single-instance lock is still held; `startup` 45 s after launch when the newest backup is
a day old (a crash or kill takes no exit backup); `pre-v<N>` just before the migration to schema version N. Kept: the newest 3 exit/startup
copies and the newest of each of the last 7 days, and the last 3 `pre-v<N>` copies. A copy that fails its check is deleted and no older one is
touched. **To restore one:** quit Storylight, copy the file you want over `%APPDATA%\Storylight\catalog.slcat`, delete `catalog.slcat-wal` and
`catalog.slcat-shm` beside it, and start Storylight. There is no restore button. The `.bak1-3` and `.pre-vN` files an older build left beside the
catalog are moved into the folder the first time a newer build opens it.

Events are keyed by `volume serial | first filename | start epoch`, deliberately
excluding the file count so a name survives shooting more into the same event; a
separate content hash detects frames added since an import. Groupings are keyed
by `collection path | first filename`.

## Known gaps

Forward-looking work (not started, or only partly) lives in the todo list (`todo_list`) instead
of here — this list is what's built but incomplete or approximate.

- **The catalog is new and lightly travelled.** The corruption rebuild, and LR sidecar interop all work in tests and on this
  machine, but haven't seen real-world mileage. The LR-import interop test
  (rating/flag/develop values appearing in Lightroom Classic) hasn't been run
  against a real LR install yet.
- **The display is plain SDR sRGB.** The viewport takes the first non-sRGB
  swapchain format with no HDR colour space, nothing reads the monitor's ICC
  profile, and there is no 10-bit or HDR output. The demosaic works in linear
  sRGB, so wide-gamut camera colour outside sRGB can clip. Display fidelity is
  the argument for the hybrid architecture, so where HDR, 10-bit and monitor
  profiles sit in the roadmap is JW's call (suggested: schedule with the HDR
  merge).
- **Demosaic is simple**: the whole image is a 2×2 quad collapse at half
  resolution (~950 ms CPU → a few ms GPU); zoomed in, the visible area is
  demosaiced at full resolution with the setting's method: Malvar-He-Cutler,
  or RCD (#76, `rcd.rs` and demosaic.wgsl; see pipeline.md). The half-resolution
  quad collapse is not AMaZE/RCD-grade.
- Develop has the full Basic panel including Texture/Clarity/Dehaze (a GPU mip
  pyramid built per image load, sampled as local contrast — see
  `crates/pipeline/src/shaders/mipgen.wgsl`), noise reduction and capture
  sharpening. The tone-curve *graph* (only the region sliders exist) and HSL
  still need their own passes.
- Grouping's pass-2 merge only reaches ~8 minutes, so a subject revisited much
  later stays in separate stacks. The descriptor is hand-rolled, not the CLIP
  embedding SPEC L-5.9b calls for.
- No split for a *collection*, only for events and groupings.
- Quality thresholds are absolute and fitted to a few collections: they want recalibration across more, and sensor noise inflates the sharpness number. A score cannot see expression, gesture or the moment (see People and faces for what it does read).
- New-collection MOVES originals (copy-verify-then-delete); tested for safety by the review workflow but not yet exercised on a real cross-volume move.
- **Auto-tags are camera-fact, develop-state and people.** On opening a collection,
  two background passes read each frame once and store the results: a metadata
  pass (camera/lens/ISO/shutter/focal/orientation/capture time) and an
  image-analysis pass (exposure, contrast, clipping, chroma, colour balance:
  the tone measurement of the 320 px thumbnail, the same numbers the rank
  reads). Tags are *derived on read* from those — camera-fact
  (`wide`/`tall`, `telephoto`, `low-light`, `night`, …) and develop-state
  (`underexposed`, `flat`, `muted`, `warm-cast`, …), searchable via the MCP
  `photo_search`. Two limits: the develop-state tags read the camera JPEG
  preview, so they describe how a frame looks *as shot* (coarse for absolute raw
  latitude), their thresholds are first-pass, and the **scene tags** (`landscape`,
  `silhouette`, …) are partly built: `outdoor`, `indoor`, `backlit` and `studio` come from the CLIP image model
  (word cuts in `describe.rs`, measured on 461 frames; only on photos whose analysis record holds the image embedding, so
  nothing changes until the model is installed). `indoor` has low reach (cut 1.3: 7 of about 25 indoor frames, none wrong); `macro`,
  `silhouette`, `golden-hour` and `night` were not reliable enough to ship. Changing the words bumps `TAG_RULES` (now 2), so the
  next start rewrites every tags line once, in the background: a lowest-class chore that waits for JW's work between collections
  (about 0.5-6 ms of reading per photo, so a few minutes for ~35,000 photos; estimated, not timed end to end). (`person`, `people`, `face` and `no-people`
  come from the subject passes, see People and faces.)
