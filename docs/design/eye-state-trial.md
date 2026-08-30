# Eye state (open / closed) trial

**Status:** in progress (facerank session, 2026-08-30). Work in progress on
`wt/facerank`; this file is the hand-off if the session is interrupted.

JW's ruling (2026-08-30): face sharpness, eyes open/closed and blown area
should all count in the rank of a frame with a judged face. No eye model
existed; research one whose code AND weights are GPL-compatible, trial it on
real frames, integrate only if reliable. A face looking down must not be
called closed if that can be avoided.

## Candidates and licences

| Candidate | Code | Weights | Training data | Verdict |
|---|---|---|---|---|
| **MediaPipe Face Landmarker**: Face Mesh V2 (478 landmarks) + Blendshape V2 (52 coefficients incl. `eyeBlinkLeft/Right`, `eyeLookDownLeft/Right`) | Apache-2.0 | Apache-2.0 (both model cards, "Licensed under Apache License, Version 2.0") | Google's own: Face Mesh from smartphone captures via an AR app, Blendshape from in-lab multi-view captures (model cards). No third-party dataset terms to inherit. | **Chosen for the trial** |
| A small open/closed eye classifier on YuNet's eye points | various | various | mostly CEW (Closed Eyes in the Wild, NUAA; terms unclear, hosted "for educational and informational purposes") or MRL Eye (infrared driver images; licence not stated) | Rejected: dataset terms unclear or unsuitable domain |
| Eye aspect ratio from a dense landmark model (PFLD, dlib 68, InsightFace 2d106) | MIT/BSD | trained on 300-W / WFLW / InsightFace data | 300-W and InsightFace's models are non-commercial research only | Rejected on licence. Face Mesh V2 gives the same EAR from Apache-2.0 weights |

Model cards (downloaded as PDFs, read 2026-08-30):
- https://storage.googleapis.com/mediapipe-assets/Model%20Card%20MediaPipe%20Face%20Mesh%20V2.pdf
- https://storage.googleapis.com/mediapipe-assets/Model%20Card%20Blendshape%20V2.pdf

Face Mesh's input: a face crop with 25% margin on every side, 256 x 256,
turned so the eyes are level (tolerates 10% shift/scale, 8 degrees roll).
Its stated limits: faces turned more than 80 degrees, under half visible, or
too small to rescale to 256 px.

## What was downloaded

- `face_landmarker.task` (zip): https://storage.googleapis.com/mediapipe-models/face_landmarker/face_landmarker/float16/1/face_landmarker.task,
  3,758,596 bytes, sha256 `64184e229b263107bc2b804c6625db1341ff2bb731874b0bcc2fe6544e0bc9ff`.
  Holds `face_detector.tflite`, `face_landmarks_detector.tflite` (2,553,590 B),
  `face_blendshapes.tflite` (955,312 B), `geometry_pipeline_metadata_landmarks.binarypb`.
- Converted with tf2onnx 1.17.0 (`crates/vision/export-face-mesh.py`):
  `facemesh_v2.onnx` (~4.9 MB), `blendshapes_v2.onnx` (~1.9 MB). Checked
  against TensorFlow Lite's interpreter: on real face crops the landmarks agree
  to 3e-4 px and the face logit to 2e-5; blendshapes to 1.2e-6. (On random
  noise the mesh differs by up to 15 px: noise is far outside its training and
  amplifies the float16 weights' rounding; not a real input.)
- Tooling: a Python 3.11 venv at `%TEMP%\eyev` (short path: tensorflow's
  headers overflow Windows' 260-character limit under the scratchpad) with
  numpy, onnx, onnxruntime, opencv-python-headless, tf2onnx, tensorflow-cpu,
  rawpy (for the CR3 embedded previews).

## The trial pipeline (`crates/vision/eye-trial.py`)

Per frame: CR3 embedded JPEG (rawpy) turned upright; YuNet (OpenCV's
`FaceDetectorYN`, the same model file as the app) at 640 on a 1280 px copy,
confidence 0.6; for each face 2% of the frame's height or more: the crop
(box centre, 1.5 x the box's longer side, turned by the YuNet eye line),
Face Mesh, Blendshapes. Writes `faces.csv` (eye aspect per eye, all 52
blendshapes, timings) and per face the crop and an eye strip with the mesh's
eye points drawn.

First looks (3 Witchy frames): `_T1A0541` eyes looking down: eyeBlink
0.58 / 0.64 with eyeLookDown 0.84 / 0.82, so a blink threshold alone would
call a downward look closed; eyeLookDown separates it. `_T1A0661` open eyes
under the hat brim: blink 0.08 / 0.00. Running over all Witchy (1797) and
Gertrude (284) frames next, then judging ~40 faces by eye.

Open: Mesh blendshape order taken from MediaPipe's own list (`_neutral` at 0,
eyeBlinkLeft 9, eyeBlinkRight 10, eyeLookDownLeft 11, eyeLookDownRight 12);
to be confirmed on the trial's clearly closed eyes.
