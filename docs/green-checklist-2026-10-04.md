# What to try in the new build (green d715df4), by hand

One line each: what to do, then what you should see.

1. **Stack columns (#705):** open a stack in a collection. The other stacks shrink to a column on the left (one or two wide) and the stack's photos slide in from the right, bigger than those cards. Click a photo: the photos become one narrow column and the big picture takes the rest. Esc twice goes back one level at a time.
2. **RCD at 100% (#711):** Settings > Image quality: three boxes, all on. Zoom a high-ISO photo (the Mt Mitchell sunrise) to 100% in Develop, then untick "…in Develop": the picture should change at once (RCD has less colour speckle and fewer maze patterns, same sharpness). Tick it again to compare.
3. **RCD in the other two:** the same box for preview-view/full-view at 100%, and for a full-size export (export it twice, box on and off, and compare the two files at 100%).
4. **Histogram while dragging:** drag Exposure in Develop. The histogram should move with the slider as you drag, not wait for you to stop.
5. **Multiple exposure (Pisgah 1177):** open the blended Pisgah frame (_T1A1177). It should look like a normal photo, not violet.
6. **Lightroom HDR DNG:** open a Lightroom HDR file (a "-HDR.dng") in the Library and in Develop. It should open as a picture, not "unreadable".
7. **Hand scores:** select a photo and press 0 to 4; the score shows on it. Then type `/rescore` in the palette on a selection and give a number: the same result.
8. **Rejected photos don't win:** in a stack that has a rejected frame, the trophy (best of stack) must never sit on a rejected photo; reject the winner and the trophy moves to another frame.
9. **Arrow through a stack (#533):** open a stack with many frames in Develop and tap the right arrow quickly through all of it, then hold the key, then go A, B, back to A: each photo should appear promptly, with no long gaps or blank pictures, and the app should not slow down.
10. **Leave and come back:** with a stack open in Develop, go to the Library and back into Develop: it should open on the photo you were on and stay quick.
11. **Something wrong?** Note the photo name, what you did, and what you saw; the log is in %LOCALAPPDATA%\Storylight\logs.
