# MediaResource: the folders Storylight looks in, and what the Library lists

Tech Lead, 2026-12-23. Todo #1135. JW drafted the rules and gave the go: "Yes but get started asap."

## What it is

A **MediaResource** is a folder the user set up in Settings > Organize > Folders. Its purpose, in JW's words: "to
indicate a root path under which we may store and list and read and write folders and photos."

The word is for code and docs. JW: "There's no reason to use that word in the UI though." On screen the list is
**Folders**, and everywhere else each one shows by its own name.

## Is a memory card one too? Evaluated: no, two types

JW asked for this to be weighed: "Evaluate whether they should be the same class /struct in the code. If so, we only
store the ones in the library in the library." The app's type for a card is `Device` (`ingest/src/lib.rs`), built fresh
each time the drives are looked at and never saved.

| | MediaResource | Card (`Device`) |
|---|---|---|
| Path and a name to show | yes | yes |
| Told apart by | its path | the volume's serial number: two cards can both be `F:` |
| Exclude, Sensitive, read-only, add new folders | yes | none apply |
| Photo count and size | no, the catalog knows | yes, counted when it's plugged in |
| Saved | in the settings | never |
| Reading it gives | folders, which become collections | shots, grouped into shoots by time |
| Deleting from it | into a holding folder, can be undone | only files whose copy was verified |
| Not there | "Offline" | simply gone |

They share a path and a name. One type would leave half its fields meaningless for each kind, and every function that
syncs, writes sidecars or deletes would have to ask which kind it was given. With two types the compiler refuses a card
there, and that guard is worth more than the few lines saved. `Device` stays as it is.

What they share is lower down: a folder, and whether its drive is there. That belongs to the location code
(@docs/design/files-and-folders.md), and both can use it. If Import later takes photos from other places (a stick with
no `DCIM`, a phone), `Device` is the type that grows.

## The rules (JW)

1. It may be read-only.
2. They may be on different drives, and one may become unavailable.
3. None may be inside another: "a flat tree".
4. Exactly one is where imports go by default. Import offers all of them, except read-only ones.
5. Each may be set to add new folders by itself. Folders that disappear are not removed.
6. The **Library** is a list of collections from all of them together, with a filter by folder. Archived and Sensitive
   collections stay out of it, in their own views under Utilities > View Collections (his 2026-10-24 ruling, kept).
7. What the Library lists: the topmost folders that hold photos directly, never counting the MediaResource itself. JW:
   "Start with that but I think we're going to have to add some nuance."
8. Photos lying directly in a MediaResource get a "loose photos" collection of their own, beside the others.

Rule 7 is not "depth 1". The default import layout is `{yyyy}/{name}`, so plain depth 1 would list years.

## What is true today (main ccd81c7b)

| Rule | Today |
|---|---|
| 1, 2, 3 | Done. Overlapping folders are refused when settings are saved (`ui_writes.rs`). |
| 4 | Done. Import's Options step has a tile per writable folder (`import_places`). The default is the folder that holds `import_destination`, so it's always exactly one. |
| 5 | Not there. Only the Synchronize button finds new folders. |
| 6 | Half. The Library shows one folder at a time, with buttons to switch (`libraryPlaceSwitchHtml`). |
| 7, 8 | In progress as #1128. |

The code has one list, `Settings.folders`, and three older fields derived from it: `library_root`, `library_more` and
`overflow`. `Settings::normalized` keeps them in step in both directions, and guesses which side was edited when they
disagree. The type is still called `OverflowRoot`, from when it meant one extra drive.

## The slices

Each lands alone, with tests that fail first.

### M1. The name. No change in behaviour.

- `OverflowRoot` becomes `MediaResource`, in its own file, `crates/ingest/src/media_resource.rs`.
- `RootKind::Library | Overflow` goes. It only ever meant "can we write here", so callers ask `read_only`.
- `catalog/src/roots.rs` becomes `media_resources.rs`: `root_of_in` → `media_resource_of`, `roots_in` →
  `media_resources`, `refuse_overflow_write` → `refuse_read_only_write`.
- Saved settings keep their JSON keys, so nothing on disk changes.
- Test: a settings file saved by v1 loads to the same values and saves back byte for byte.

### M2. The list is the only truth.

- `library_root`, `library_more`, `overflow`, `library_exclude` and `library_sensitive` stop being fields. Readers ask the
  list: `default_import()`, `writable()`, `read_only()`. About 250 uses in 24 files, most of them tests.
- Old settings files still load: the old keys are read once and turned into the list, as `from_fields` does now.
- The two rebuild notes (`library-root.txt`, `overflow-roots.json`) become one, `media-resources.json`. The old two are
  still read when the new one is missing.
- The rule that skips a year folder the default import folder also has stays, measured against `default_import()`.
- `library.overflow.run` (read one folder) becomes `library.sync.run` with a `path`; the MCP tool follows.
- Tests: v1 settings with one folder, several, a read-only one, and none; a damaged catalog rebuilds the whole list.

### M3. The Library shows every folder's collections together.

- The switch buttons go. The Filter card gains the folders as checkboxes, all on, shown only when there are two or more.
- It applies in the Library, Archived and Sensitive views, and is remembered for each.
- Two collections with the same name: the tile adds its folder's name.
- An offline folder's collections stay listed with today's Offline word.
- Everything filtered out: the empty text says so and names the Filter.
- Tests (ui-smoke): two folders list together; unticking one hides only its own; one folder shows no checkboxes; a new
  folder added later starts ticked.
- Measure the Library's time to draw with all folders before and after. It must not block the page.

### M4. The loose photos collection's name.

- "Loose photos" with one folder, "Loose photos (Pictures)" with several. Only when there are any.
- Label only: the collection stays the row for that folder, so its flags, stacks and history are kept. After #1128.

### M5. New folders are added by themselves.

- A checkbox on each folder in Settings: "Add new folders automatically".
- Storylight looks at start once the page is up, when a missing drive comes back, and when its window comes to the
  front, at most every 15 minutes. It runs as a background chore through the same code as Synchronize, so the excluded
  folders, the skipped years and born-Sensitive all hold, and a collection the user removed stays removed.
- No live watching of the disk in this version: Windows drops events in bursts and on network drives, so the look would
  be needed anyway.
- Says something only when it found something: "3 new folders in Pictures".
- It never runs on the window's thread or the page's, and never reads an offline drive.
- Tests: a new folder appears after a look; a removed collection doesn't come back; an unticked folder is not read; two
  triggers in a row give one look.
- Measure a look over a big library that has nothing new, on an SSD and on a hard disk.

**Open, for JW (468): is the box ticked by default?** Recommended: yes. M5 is last, so nothing waits on it.

## Words that are wrong today, fixed with the slice that touches them

- `ingest/src/dest.rs` and the Import tiles call a MediaResource a "collection" ("Which collection"). It's a folder (M1).
- The hint under Settings > Folders says nothing is written next to photos in the other folders. True only of read-only
  ones since #896 (M3).
- README's glossary: "catalog" is the database file; "Library" is the list of collections; MediaResource is added (M1).

## Order

M3 needs nothing from the others and is what JW will notice, so it goes first. M1 then M2, after #1128 lands, because
they touch the same files. M4 after #1128. M5 after M2.

None of it goes into 1.0.1: branches can be built now, and land once that release's sha is chosen.
