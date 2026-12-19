# Lightroom crop and rotation test (todo #92, about 10 minutes)

What it settles: whether a photo you straighten, rotate or flip in Storylight comes out the same way in
Lightroom. Since #738 Storylight's Straighten +5 turns the picture clockwise as Lightroom's Angle does, and writes
the angle to the sidecar as it is (an earlier build wrote it with the sign flipped, a guess that this test's first
run disproved), and writes the crop edges with no rotation or flip at all. If either is wrong, every photo Storylight
hands back to Lightroom leans the wrong way or has its crop on the wrong edges. Nothing else in Storylight changes
because of this test; it only reads what Lightroom shows.

Use three COPIES of one raw, not your originals (the test writes a sidecar next to each), in a throwaway folder such
as `%USERPROFILE%\storylight-wt\_pictures\lr-crop-test\`: `A.CR3`, `B.CR3`, `C.CR3`. Any landscape-format frame with a
clear horizon or a straight edge works.

## In Storylight (4 minutes)

1. Add the folder as a collection and open `A` in Develop.
2. **A, straighten:** move Straighten to **+5.0°** and nothing else. Note which way the horizon tilts on the screen
   (the picture turns clockwise or counter-clockwise). Write it down: "Storylight +5 turns the picture ___".
3. **B, crop and rotate:** drag a crop that cuts off a lot of the LEFT side and a little of the top (a crop that is
   clearly not symmetric), then press Rotate 90° right once.
4. **C, crop and flip:** the same left-heavy crop as B, then press Flip left-to-right once.
5. Make sure the sidecars are written: quit Storylight (it writes them on exit). In the folder you should now see
   `A.xmp`, `B.xmp`, `C.xmp`.

## In Lightroom (6 minutes)

1. Import the folder into Lightroom (Add, leave the files where they are). Lightroom reads the sidecars on import.
   If the photos were already in Lightroom: select them, Metadata > **Read Metadata from Files**.
2. Open each in the Develop module and look at the Crop tool (press R). Answer:

| | What to look at | Storylight did | Lightroom should show |
|---|---|---|---|
| A | Which way does the horizon tilt now? | +5.0 straighten | Level the same way as Storylight's picture (not tilted the other way) |
| B | Is the picture rotated 90° right like Storylight's? Is the crop kept on the left side? | rotate right, left-heavy crop | Rotated, with the crop where Storylight shows it |
| C | Is the picture mirrored? Is the crop kept on the left? | flip, left-heavy crop | Mirrored, crop where Storylight shows it |

3. For each, tell us one of: **same as Storylight**, **opposite** (A: tilted the other way; B/C: crop on the wrong
   side, or not rotated or flipped), or **not applied** (Lightroom shows no crop at all).

## Two more checks while you are in Lightroom (3 minutes, optional but they close todo #93)

4. On A, in Lightroom, mark it **Rejected** (X), then Metadata > **Save Metadata to File**. Open `A.xmp` in a text
   editor. Is the line `storylight:Flag` still there? (Search the file for "storylight".)
5. Start Storylight again and open the folder. Is A still rejected, or did Storylight put its old flag back? A reject
   made in Lightroom that Storylight overrides is the lost-update problem in #93.

## What to send back

One line per photo (A, B, C) with same / opposite / not applied, the tilt direction you wrote down for A, and the
answers to checks 4 and 5. With that we fix the sign or add orientation to the writer, with a test built from your
answer.
