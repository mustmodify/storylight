# Files and folders, and where exports go

Tech Lead, 2026-12-12, from a design conversation with JW. His words: "create a struct called File. Create a struct
called Folder. ... I want you to create an abstraction that will work on any OS, on the web, ftp, http, whatever. I
want you to use it everywhere we reference files. ... on windows, I'm expecting a windows file path to look like a
windows file path. On linux, I'm expecting ... a linux file path." And: "it needs to be done well and thoroughly.
Files are core."

Two parts:
- Part A: `File` and `Folder` everywhere.
- Part B: an export crate whose destinations take a `File`. Only "this computer" is built now; S3, GitHub and Instagram
  were designed to test the shape.

## What is wrong today (main, 2026-12-12)

Paths travel as plain `String`s. `ingest::pathkey` defines good rules: a portable catalog key (forward slashes, ASCII
lower case), and `display()` to put the platform's separators back. But nothing forces their use:

- 718 calls into `pathkey`;
- 366 functions taking `path: &str`;
- 64 hand-written slash swaps in Rust, and 51 in the page's JavaScript.

Showing a path properly is optional. Any string that skips `display()`, or joins a key to a native file name, comes
out with mixed `/` and `\`. Separately, `canon()` lowercases on every platform. On Linux, `Photo.CR3` and `photo.cr3`
are two files, and they would become one catalog row.

## Part A: the location of bytes

A location has four parts. JW: "a store, a path, and a filename, and possibly a file type."

| Part | Examples |
|---|---|
| **Store**: which disk or service | a drive or share on this computer; an S3 bucket; a GitHub repo and branch; a web host |
| **Path**: the folders inside the store | `Photos\2026\Shoot`; `photos/2026/shoot`; S3's key prefix |
| **Name**: the file's own name | `IMG_0001.CR3` |
| **Type**: what the bytes are | from the extension when there is one; kept explicitly as a MIME type (`image/jpeg`) because URLs and S3 objects often have none, and S3 and Instagram need it stated |

Two types are built on it. `Folder` is a store plus a path. `File` is a folder plus a name, plus a type.

Separate types, not one `Path` (JW was open to either). A function that needs a file can't be handed a folder, and the
compiler says so. `Path` would also collide with Rust's own `std::path::Path`. `File` collides with `std::fs::File` (an
open file handle). Our code says `File` for ours, and always writes `std::fs::File` in full for the standard one.

### Rules

1. **Made once, from anything.** `File::parse` and `Folder::parse` accept a path typed or pasted by a person, a
   catalog key or a URL. They take either separator, any case, trailing separators, a drive root, a UNC share
   (`\\server\share`), a `\\?\` long path or a `file://` URL. After that, no code touches the string.
2. **Shown the platform's way, always.** `Display` gives `<drive>:\Pictures\2026\IMG_0001.CR3` on Windows,
   `/home/name/Photos/2026/IMG_0001.CR3` on Linux and macOS, and the URL as written for a remote store. Display is the
   ONLY way a location becomes text for a person or the page, so a mixed path cannot be produced.
3. **The catalog key is unchanged.** `key()` gives today's stored form (forward slashes, ASCII lower case where case
   is folded). So there is no schema migration, no sidecar change, and keys stay byte-identical on the existing catalog.
4. **Case follows the store.** Case is folded where the file system ignores case (Windows; macOS's default disks) and
   kept where it doesn't (Linux; S3; GitHub). It's a property of the store, not of the computer the code runs on.
5. **Every platform is testable on every platform.** The path grammar (separators, roots, case) is a value
   (`Style::Windows`, `Style::Unix`, `Style::Url`), not a `cfg!`. So the Linux rules are tested on JW's Windows
   machine too. The grammar is our own (about 200 lines in `ingest::location`), not the `typed-path` crate: keys must
   stay byte-identical to today's `canon` text rules, which a component model would re-normalise (Dev-3, #1070 A1,
   ruled 12-15). An oracle test holds it to the old `canon` over thousands of spellings. `std::path::PathBuf` is still
   what real disk I/O uses.
6. **One set of operations:**
   - `parent`, `join`, `name`, `stem`, `extension`, `with_extension`;
   - `sidecar()` (the `.xmp` beside a raw);
   - `is_under` (on a separator boundary: finding #8);
   - `relative_to`.

   No other code splits, joins or swaps separators. A source check, in the style of the commands parity test, fails
   on `replace('\\', "/")`, `replace('/', "\\")` or a hand-built key outside the module, in Rust and in `ui/*.js`.
7. **Disk-only operations refuse other stores plainly.** Open, stat, move to the Recycle Bin and show in Explorer take
   a `File` or `Folder`, and refuse a remote one with a plain message.
8. **The page gets `{ key, shown }`.** It shows `shown`, sends `key` back, and never builds or edits a path.
9. **Windows' `\\?\` prefix never reaches a person** (`dunce`, already in our dependency tree).

## Part B: exports and destinations

### What each destination thinks a file is

| Destination | "Where" | Folders | What comes back |
|---|---|---|---|
| This computer | a folder | real | the new file's location |
| S3 | bucket + key | a key prefix only | key + web address |
| GitHub | repo + branch + path | real, but a write is a **commit** | commit + path + web address |
| Instagram | an account | none: a **post**, not a file | post id + link |

### The shape (it follows LightCraft's seam: render first, write second)

1. **Render** (the existing renderer, which knows nothing of destinations): raw to finished bytes, name, size and type,
   staged as a `File` in a temporary folder.
2. **Send** (the destination): each staged file goes into a **batch**. This computer copies it; S3 uploads it;
   GitHub uploads a blob; Instagram makes a child container.
3. **Finish** (the destination):
   - this computer: a spot-check (read back, size and fingerprint, like import's verify);
   - S3: compare the returned checksum;
   - GitHub: one commit for the whole batch, through the Git Data API (blobs, tree, commit, move the branch), with no
     local clone;
   - Instagram: publish the post, or a carousel for up to 10 photos.
4. **Tidy** (shared, outside the destinations): delete the staged files. It also runs on cancel and on failure.

The interface is one verb, not CRUD:
- `start(details) -> Batch`, `batch.add(file, item_details)`, `batch.finish() -> receipts`;
- `rules()` (formats, maximum size, whether a caption is needed);
- `can()` (optional extras such as replace or remove a previous export, which a destination supports or doesn't).

Each destination has its own details (GitHub: repo, branch, message; Instagram: account, caption, alt text; S3:
bucket, prefix, public). Each says whether its batch is **all or nothing** (GitHub, Instagram) or **file by file**
(this computer, S3). So a failure is reported honestly: "nothing was published", or "12 of 37 were copied".

**Receipts** go into the catalog: what was sent where, and when. That lets the app show where a photo has been
exported, replace an earlier export instead of duplicating it, and chain exports (an S3 address feeding Instagram).
Running an export stays a COMMANDS row (JW's rule, CODING.md 6c); writing receipts goes through `change.rs`.

**Credentials** never live in a `File`, a destination or the catalog. They stay in the operating system's credential
store; the destination names which one, and the person signs in themselves.

**The crate:** `export`. It holds the destination interface, the batch and the receipt, plus one module per
destination, each behind a Cargo feature. Built now: `local`. Sketched only: `s3` (likely through OpenDAL, one API over
many stores), `github` and `instagram`. Instagram's public API has wanted a public address for photos rather than raw
bytes; check the current docs when it is built.

## Steps (each its own sha, test-first, plan to the Code Reviewer first: this touches every crate)

A1. The location module (in the base crate, `ingest`): `Store`, `Folder`, `File`, `Style`, the rules above, with
    tests over every input spelling on both styles. `pathkey`'s functions become thin wrappers over it, so nothing
    else changes yet. Golden test: every key in a catalog shaped like JW's comes out byte-identical.
A2. Crate by crate, smallest first: catalog, library, pipeline, vision, then the app. Signatures take `&File` /
    `&Folder`; that crate's hand-written slash code goes; the source check covers that crate from then on.
A3. The page: commands return `{ key, shown }`; the JavaScript slash handling goes; a ui-smoke check finds no
    mixed-separator text on any screen.
A4. `pathkey` is removed; the source check covers everything.
B1. The `export` crate with the `local` destination, and today's Export (photo.export.run) moved onto render → send →
    finish → tidy, with receipts. After A1.

No behaviour change on JW's catalog in any step of part A.
