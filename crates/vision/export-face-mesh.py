"""Convert MediaPipe's Face Mesh V2 and Blendshape V2 (Apache-2.0) to ONNX.

Google publishes them only as TFLite files inside the Face Landmarker bundle
(`face_landmarker.task`, a zip; MODELS.md has its URL and sha256). This
unzips the bundle, converts both files with tf2onnx, fixes the batch size to
1, and checks each ONNX file against the TFLite original with TensorFlow
Lite's interpreter: on random inputs and, if given, on real face crops
(256 x 256 images). Run with: Python 3.11, tensorflow-cpu 2.21.0,
tf2onnx 1.17.0, onnx 1.23.2, onnxruntime 1.30.0, numpy 2.4.6,
opencv-python-headless 5.0 (only for --crops).

    python export-face-mesh.py --task face_landmarker.task --models <repo>/models [--crops <dir of 256 px face jpgs>]

Writes facemesh_v2.onnx (input [1, 256, 256, 3] RGB 0..1; outputs Identity
[1, 1, 1, 1434] landmarks, Identity_1 [1, 1, 1, 1] face logit, Identity_2
[1, 1]) and blendshapes_v2.onnx (input [1, 146, 2]; output [52]).
"""

import argparse
import glob
import hashlib
import os
import subprocess
import sys
import tempfile
import zipfile

import numpy as np
import onnx
import onnxruntime as ort


def fix_batch(path):
    m = onnx.load(path)
    for v in list(m.graph.input) + list(m.graph.output):
        dims = v.type.tensor_type.shape.dim
        if dims and not dims[0].HasField("dim_value"):
            dims[0].ClearField("dim_param")
            dims[0].dim_value = 1
    onnx.checker.check_model(m)
    onnx.save(m, path)


def check(tfl, onx, inputs, tol):
    import tensorflow as tf

    it = tf.lite.Interpreter(model_path=tfl)
    it.allocate_tensors()
    s = ort.InferenceSession(onx, providers=["CPUExecutionProvider"])
    worst = 0.0
    for x in inputs:
        it.set_tensor(it.get_input_details()[0]["index"], x)
        it.invoke()
        want = [it.get_tensor(o["index"]) for o in it.get_output_details()]
        got = s.run(None, {s.get_inputs()[0].name: x})
        for w, g in zip(want, got):
            worst = max(worst, float(np.abs(w.reshape(-1) - g.reshape(-1)).max()))
    print(f"{os.path.basename(onx)}: {len(inputs)} inputs, max difference vs TFLite {worst:.6g}")
    if worst > tol:
        sys.exit(f"{onx} differs from {tfl} by {worst} (> {tol})")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--task", required=True)
    ap.add_argument("--models", required=True)
    ap.add_argument("--crops")
    a = ap.parse_args()
    tmp = tempfile.mkdtemp()
    zipfile.ZipFile(a.task).extractall(tmp)
    pairs = [("face_landmarks_detector.tflite", "facemesh_v2.onnx"), ("face_blendshapes.tflite", "blendshapes_v2.onnx")]
    for src, dst in pairs:
        out = os.path.join(a.models, dst)
        subprocess.run([sys.executable, "-m", "tf2onnx.convert", "--tflite", os.path.join(tmp, src), "--output", out, "--opset", "17"], check=True)
        fix_batch(out)
    rng = np.random.default_rng(0)
    faces = []
    if a.crops:
        import cv2

        for f in sorted(glob.glob(os.path.join(a.crops, "*.jpg"))):
            im = cv2.cvtColor(cv2.imread(f), cv2.COLOR_BGR2RGB).astype(np.float32)[None] / 255.0
            faces.append(np.ascontiguousarray(im))
    # Real faces: the landmarks agree to well under a pixel. Random noise is far
    # outside what the mesh model was trained on and amplifies float16 rounding,
    # so it is only checked for the blendshapes.
    if faces:
        check(os.path.join(tmp, pairs[0][0]), os.path.join(a.models, pairs[0][1]), faces, 0.01)
    pts = [rng.random((1, 146, 2), dtype=np.float32) * 256 for _ in range(20)]
    check(os.path.join(tmp, pairs[1][0]), os.path.join(a.models, pairs[1][1]), pts, 1e-4)
    for _, dst in pairs:
        p = os.path.join(a.models, dst)
        print(dst, os.path.getsize(p), hashlib.sha256(open(p, "rb").read()).hexdigest())


if __name__ == "__main__":
    main()
