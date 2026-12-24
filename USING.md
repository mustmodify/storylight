# Using Storylight

Storylight is a photo app for Windows for people who shoot raw. You point it at the folders your photos are already in,
or import them from a camera card. It groups the frames of a shoot into stacks, lets you cull, rate and flag, and helps
you edit, by hand with sliders or by letting it propose a starting point that fits that photo. Whatever it proposes,
you stay in control of every slider.

It is free software, licensed GPL-3.0-or-later (see [LICENSE](./LICENSE)). Third-party licences are in
[THIRD-PARTY.md](./THIRD-PARTY.md) and [NOTICE](./NOTICE).

This is the first public version. Expect rough edges, and please tell us about them (see "If something goes wrong").

## What it needs

- Windows 11, or Windows 10 21H2 or later.
- A graphics card that supports DirectX 12. Storylight does its picture work on the graphics card, and its optional AI
  tools use DirectML, so no CUDA or special card is needed. Without a suitable card it falls back to Windows' software
  renderer, which works but is slow.
- 16 GB of memory is recommended.
- Disk space: the app itself is small. The optional AI tools are separate downloads (see below), from under 1 MB to
  about 220 MB each.

## Your photos

Storylight never changes your photo files. It keeps its catalog, edits and thumbnails in its own folder in your
Windows profile. Next to a raw file it writes a small `.xmp` sidecar holding your flags, label and edits, the same kind
of file Lightroom uses, so the two can read each other's flags and basic edits. Uninstalling Storylight leaves your
photos, the sidecars and Storylight's own catalog in place.

## Install

1. Download the installer (`Storylight_<version>_x64-setup.exe`) from this repository's Releases page.
2. Run it. It installs into Program Files for everyone on the computer, so Windows asks once for an administrator's
   permission. Your catalog, settings and caches stay in your own Windows profile. If version 1.0 is installed, its
   program files are removed and your data is left as it is; if you connected Storylight to Claude Code, press **Set up
   MCP for Claude Code** again (Settings, Integrations).
3. The installer is not code-signed yet, so Windows may show "Windows protected your PC". Click **More info**, then
   **Run anyway**. It only asks once.
4. Start Storylight. On the first start it asks where you want to store your photos (imports go under that
   folder), then offers to import from a card or to add a folder you already have.

Storylight checks this repository's Releases list at most once a day and tells you when a newer version is out. It
sends nothing else and installs nothing for you; you can turn the check off in Settings.

## The AI tools are optional downloads

Storylight can find faces, people and subjects, describe a photo in words, remove a distracting object, and reduce
noise with a trained model. Each uses a model file that the app downloads only when you ask, from its Models list, and
checks against a known fingerprint before using it. One is fetched without asking: the region model (39 MB), the first
time you use Auto Texture, a sky or other region mask, or Smooth backdrop; Auto's sliders don't wait for it. The models
run on your computer; your photos are never uploaded.
Each model's licence and source is listed in [THIRD-PARTY.md](./THIRD-PARTY.md).

## Lens corrections

Storylight uses the lensfun lens database (licensed CC BY-SA 3.0) for distortion, vignetting and colour-fringe
corrections. It downloads the database (about 5 MB) by itself the first time a photo needs it; until it arrives the
photo is shown uncorrected. If the download fails, it tries again the next time you start Storylight. To use your own
copy instead, choose its folder in Settings: then nothing is downloaded.

## Raw files it can't develop yet

Most cameras' raw files work. Fujifilm X-Trans, four-colour and monochrome sensors are not supported yet; Storylight
says so on those photos instead of failing.

## If something goes wrong

Open an issue on this repository and attach a problem report:

1. In Storylight, press `/` to open the command bar, type `report` and choose **Save a problem report…**
2. The card shows exactly what the report holds (the log, the versions, and the folder and photo names it mentions)
   before anything is saved. Nothing leaves your computer unless you attach the file yourself.
3. In the issue, say what you did, what you expected, and what happened instead.

Please don't attach your photos.

## For contributors

The principles, the architecture and the process are in [README.md](./README.md),
[ARCHITECTURE.md](./ARCHITECTURE.md), [CONTRIBUTING.md](./CONTRIBUTING.md) and [CODING.md](./CODING.md).
