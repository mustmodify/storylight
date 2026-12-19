<!--
DRAFT for the Tech Lead (#1088): the words are theirs to approve, and three facts are marked CONFIRM because the repository does not settle them.
It is README-USERS.md until the Tech Lead rules on the split; then it becomes the README that visitors see and the contributor README moves.
-->

# Storylight

Storylight is a photo app for Windows for people who shoot raw. You point it at the folders your photos are already in. It groups the frames of a
shoot into stacks, lets you cull, rate and flag, and helps you edit, either by hand with sliders or by letting it propose a starting point that fits that
photo. Whatever it proposes, you stay in control of every slider.

It is free software, licensed GPL-3.0-or-later (see [LICENSE](./LICENSE); third-party licences are in [THIRD-PARTY.md](./THIRD-PARTY.md)).

## What it needs

- Windows 11, or Windows 10 21H2 or later.
- A graphics card that supports DirectX 12. Storylight does its picture work on the graphics card, and its optional AI tools use DirectML, so no
  CUDA or special card is needed. Without a suitable card it falls back to Windows' software renderer, which works but is slow.
- 16 GB of memory is recommended.
- Disk space: the app itself is small. The optional AI tools are separate downloads (see below), from under 1 MB to about 220 MB each.
- Your photos stay where they are. CONFIRM: Storylight reads your files in place and stores its own data (catalog, edits, thumbnails) in its own
  folder, not next to your photos.

## Install

CONFIRM: there is no public installer yet. When there is one this section will say where to download it and what to click. Until then, building from source
is for contributors and is described in [CONTRIBUTING.md](./CONTRIBUTING.md).

## The AI tools are optional downloads

Storylight can find faces, people and subjects, describe a photo in words, remove a distracting object, and reduce noise with a trained model. Each of those
uses a model file that the app downloads only when you ask, from its Models list, and checks against a known fingerprint before using it. The models run on your computer. Each model's licence and source is listed in [THIRD-PARTY.md](./THIRD-PARTY.md).

## Lens corrections

Storylight can use the lensfun lens database for distortion, vignetting and colour-fringe corrections. The database is licensed CC BY-SA 3.0, so it is not
included: download your own copy from https://lensfun.github.io/ and point Storylight at it.

## If something goes wrong

CONFIRM: where to report a problem is not decided. The plan is the project's issue tracker once the repository is public. Please include:

1. What you did, what you expected, and what happened instead.
2. The Windows version and the graphics card.
3. The log file for the day it happened, from the app's log folder. It contains file names from your library, so look it over and remove anything you
   do not want to share.

Please do not attach your photos.

## For contributors

The rules, the architecture and the process are in [README.md](./README.md), [CONTRIBUTING.md](./CONTRIBUTING.md) and [CODING.md](./CODING.md).
