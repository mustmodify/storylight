# Eye state (open / closed) trial

**Status:** done (facerank session, 2026-08-30); the reading is built into
the analysis (@crates/library/src/subjects.rs, `rubric::face::EyesOpen`).
AI recommendation and calls, for JW to review: docs/DECISIONS-TO-REVIEW.md
(2026-08-30, face rank).

JW's ruling (2026-08-30): face sharpness, eyes open/closed and blown area
should all count in the rank of a frame with a judged face. No eye model
existed; find one whose code AND weights are GPL-compatible, trial it on real
frames, integrate only if reliable. A face looking down must not be called
closed if that can be avoided.

## Candidates and licences

| Candidate | Code | Weights | Training data | Verdict |
|---|---|---|---|---|
| **MediaPipe Face Landmarker**: Face Mesh V2 (478 landmarks) + Blendshape V2 (52 coefficients incl. `eyeBlinkLeft/Right`, `eyeLookDownLeft/Right`) | Apache-2.0 | Apache-2.0 (both model cards: "Licensed under Apache License, Version 2.0") | Google's own: Face Mesh from smartphone captures via an AR app, Blendshape from in-lab multi-view captures (model cards). No third-party dataset terms to inherit | **Chosen** |
| A small open/closed eye classifier on YuNet's eye points | various | various | mostly CEW (Closed Eyes in the Wild, NUAA; terms unclear, hosted "for educational and informational purposes") or MRL Eye (infrared driver images; licence not stated) | Rejected: dataset terms unclear, and infrared is the wrong domain |
| Eye aspect ratio from a dense landmark model (PFLD, dlib 68, InsightFace 2d106) | MIT/BSD | trained on 300-W / WFLW / InsightFace data | 300-W and InsightFace's models are non-commercial research only | Rejected on licence. Face Mesh gives the same ratio from Apache-2.0 weights (stored as `aspect`) |

Model cards (PDFs, read 2026-08-30):
https://storage.googleapis.com/mediapipe-assets/Model%20Card%20MediaPipe%20Face%20Mesh%20V2.pdf,
https://storage.googleapis.com/mediapipe-assets/Model%20Card%20Blendshape%20V2.pdf.
Face Mesh's input is a face crop with 25% margin on every side, 256 x 256,
turned so the eyes are level (it tolerates 10% shift or scale and 8 degrees
of roll). Its stated limits: faces turned more than 80 degrees, under half
visible, or too small to rescale to 256 px.

## Models and conversion

The bundle (`face_landmarker.task`, 3.76 MB, URL and sha256 in
@crates/vision/MODELS.md) is the only form Google publishes; its two TFLite
files are converted to ONNX by @crates/vision/export-face-mesh.py
(tf2onnx 1.17.0) and checked against TensorFlow Lite's own interpreter: on 40
real face crops the landmarks agree to 6e-4 px and the face logit to 2e-5;
the blendshapes agree to 2e-6. On random-noise images the mesh differs by up
to 15 px: noise is far outside what it was trained on and magnifies its
float16 weights' rounding; it is not an input the app gives it.

Tooling (not in the repo, not needed by the app): Python 3.11 with numpy,
onnx, onnxruntime, opencv-python-headless, tf2onnx, tensorflow-cpu, rawpy (for
the CR3 previews), in a venv at a short path (`%TEMP%\eyev`), because
tensorflow's headers overflow Windows' 260-character path limit deeper down.

## The trial

`crates/vision/eye-trial.py`, per frame: the CR3's embedded JPEG turned
upright; YuNet (OpenCV's `FaceDetectorYN`, the app's model file) at 640 on a
1280 px copy, confidence 0.6; for each face 2% of the frame's height or more,
the crop (box centre, 1.5 x the box's longer side, turned by YuNet's eye
line), Face Mesh, Blendshapes. It ran over all 1797 Witchy and 284 Gertrude
frames: 2883 faces in 1892 frames, 2542 of them "judged-like" (confidence
0.75 or more, 4% of the frame's height or more).

**Labels.** 52 of those faces, drawn at random in strata so closed and
looking-down faces were well represented (Witchy: 14 with a high blink value,
8 middling, 8 low, 8 the mesh was unsure of; Gertrude: 5 high, 5 low, 4
unsure), labelled by eye from the face crop and a magnified eye strip, with
the numbers hidden: **open 20, closed 17, looking down with the lids lowered
11, not a usable face 4** (a hand, strings, two blurred backs of heads).

**The rule** (`rubric::face`): judge a face only when Face Mesh is at least
0.5 sure the crop holds a face; then the more-closed eye's `eyeBlink` decides:
4 up to 0.5, 0 from 0.7.

| | Called closed (blink 0.5+, mesh sure) | Not called |
|---|---|---|
| Open (20) | **0** | 20 |
| Closed (17) | **11** | 6 (5 the mesh lost: profile or a hard tilt; 1 at 0.49) |
| Looking down, lids lowered (11) | 8 | 3 |
| Not a face (4) | 0 (all four mesh-unsure) | 4 |

So an open eye was never called closed, and among faces the mesh could follow,
11 of 12 closed ones were found. Without the mesh-confidence gate, two non-faces
(0.74, 0.98) would have been called closed.

**Looking down could not be separated from closed.** The blendshapes'
`eyeLookDown` is as high on closed eyes (0.80-0.95) as on lowered ones
(0.62-0.92), the lid opening (`aspect`) is as small (0.02-0.13 both), and a
second mesh pass aligned on the first pass's eye corners, or the crop turned
by up to 45 degrees, did not rescue the faces the mesh lost (it put a 0.99
"face" on a hand). What the rubric does instead: it reads the lids, and says
so. A face looking down far enough to lower the lids over the eyes is graded
like closed eyes; a face looking down with the eyes still visible (the
Gertrude boy reading, `_T1A3203`) reads 0.14-0.22 and is open. The issue's
text says lowered lids read the same. In a burst where every frame looks
down, every frame is capped alike, so the order among them is unchanged
(the cap lowers the face sub-score, not the whole rank; see best-of-stack).

**Cost** (Python, idle priority, one thread per model): Face Mesh median
13.5 ms, blendshapes 2 ms per face. In the app (release `subjects_probe`,
one worker): median 21 ms a frame on the Witchy trial frames (one face), 61 ms
on the oak chorus (5-6 faces), 91-99 ms on Gertrude (up to the 6 largest
read), about 15 ms a face including the crop; details in DECISIONS.

Annotated crops (not in git): `C:\Users\jw\storylight\trial-out\eyes\`:
`verdict_1.jpg` .. `verdict_4.jpg` (each labelled face: crop, eye strip with
the mesh's eye points, my label, the model's verdict and values),
`labelled.csv` (the 52 labels with values), `faces_all.csv` (all 2883 faces).

Blendshape order: MediaPipe's (`_neutral` at 0, `eyeBlinkLeft` 9,
`eyeBlinkRight` 10, `eyeLookDownLeft` 11, `eyeLookDownRight` 12), confirmed
by the closed eyes lighting up 9 and 10. Which physical eye "Left" names was
not settled (the one-eye-closed faces disagree); the rule takes the
more-closed of the two, so it doesn't matter.
