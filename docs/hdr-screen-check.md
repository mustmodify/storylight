# HDR merge screen check (todo #723, about 10 minutes)

What it settles: whether the HDR screen now does what you asked after your first real use (sideways pictures, a soft
merged picture, dead Compare and tabs, "What does 14% mean?", an Eligibility tab with nothing to tell you what to do).
Nothing here changes your photos: the screen only reads the bracket and writes one new merged DNG next to it, which you
can undo.

Use the same bracket as before: the three portrait exposures `_T1A8101`, `_T1A8102`, `_T1A8103` of the waterfall, in
`E:\Photography\2026\Greenland Creek Falls\`. If a merged `_t1a8101-SL-HDR.dng` is already there from last time, undo
that merge first (the Undo in the stack) so you start from "no merge yet".

## 1. Open the screen (2 minutes)

1. Open the stack that holds the three exposures and open the HDR merge screen for it.
2. **Every picture is upright.** The three exposures in the left column, and the big picture, should all stand up like
   your photos do in the Library. Nothing sideways.
3. **A preview appears by itself.** The big picture shows the middle exposure with "Preparing the merge…", then, in
   about 3 seconds, switches to the merge (the left column gets a "Preview" card, and a note says it is a lower
   resolution preview). You have not pressed anything yet.
4. Click the other exposures in the left column: each shows in the big picture. Click "Preview" to go back.
5. **Hide sources** (top right, next to Back) gives the picture the left column's room; Show sources brings it back.

## 2. Merge (2 minutes)

1. Press **Merge HDR**. It makes the full-size picture (it takes longer than the preview). When it is done the big
   picture is the merged picture and the left column gets a "Merged" card.
2. **It should look sharp, not smeared.** Zoom in on the rocks and the water edge in the big picture. Tell us if it
   still looks soft anywhere (a soft look at this size was a bug in how the screen drew the file; the merge itself is
   about 5-15% softer than the single middle exposure, with a few magenta specks at the brightest water edge, which we
   know about).

## 3. Problems and Compare (3 minutes)

1. Press **Problems**. The coloured areas now sit ON the merged picture (you can see the photo through them), and they
   line up with the right places. Click the picture: the line under the legend names what is at that spot.
2. Read the legend. Each line should say what it means and how much of the picture it covers, for example "Something
   moved: only the Base (0 EV) was used here — 14% of the picture". The sentence under it says these areas got no
   extra range from the other exposures. Does "14%" now make sense?
3. Press **Compare**. It is never greyed out: the merged picture beside the middle exposure (the Base), and beside the
   camera's own HDR JPG if the bracket has one (this one has none, so two pictures).

## 4. Eligibility (3 minutes)

0. Before you press Merge HDR (or after undoing it), click **Eligibility**: it should say to merge first, not sit dead.
1. With the merge made, open the **Eligibility** tab. The first line says you only need it to fix a problem area. Under it, a list "What
   the automatic merge had trouble with", each problem named by what it is ("Something moved · Base only · 14%").
2. The big picture is coloured by which exposures each region may use, with a small legend (problems in orange).
3. Click an exposure in the left column: the picture shows only where that exposure may be used (the rest is dimmed).
   Click it again to clear.
4. Click a problem in the list. If its Base is too bright or too dark there is an **"Allow … here"** button: press
   it, look at the big picture, then undo it (Ctrl+Z, or the history).
5. "All regions" at the bottom opens the full list, problems first.

## What to tell us

For each of 1 to 4, one of: **fine**, **confusing** (say where), or **wrong** (say what you saw). Two things we did
NOT do, so do not look for them: the Eligibility and Contribution tabs work on the saved merge only (before
Merge HDR they open on one line, "Merge HDR first, then choose which exposures to use where.", with the Merge HDR
button; the preview is for looking only), and the merge engine itself is unchanged.
