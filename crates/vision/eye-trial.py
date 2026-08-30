"""Eye-state trial: YuNet faces -> MediaPipe FaceMesh V2 (ONNX) -> Blendshape V2 (ONNX).

Usage: python eyetrial.py <out_dir> <models_dir> <frame paths...|@listfile>
Writes faces.csv (one row per face), and per face a crop (eyes region) jpg.
"""
import csv
import math
import os
import sys
import time
from multiprocessing import Pool

import cv2
import numpy as np
import onnxruntime as ort
import rawpy

BS_IDX = [0, 1, 4, 5, 6, 7, 8, 10, 13, 14, 17, 21, 33, 37, 39, 40, 46, 52, 53, 54, 55, 58, 61, 63, 65, 66, 67, 70, 78, 80,
          81, 82, 84, 87, 88, 91, 93, 95, 103, 105, 107, 109, 127, 132, 133, 136, 144, 145, 146, 148, 149, 150, 152, 153, 154, 155, 157,
          158, 159, 160, 161, 162, 163, 168, 172, 173, 176, 178, 181, 185, 191, 195, 197, 234, 246, 249, 251, 263, 267, 269, 270, 276, 282,
          283, 284, 285, 288, 291, 293, 295, 296, 297, 300, 308, 310, 311, 312, 314, 317, 318, 321, 323, 324, 332, 334, 336, 338, 356,
          361, 362, 365, 373, 374, 375, 377, 378, 379, 380, 381, 382, 384, 385, 386, 387, 388, 389, 390, 397, 398, 400, 402, 405,
          409, 415, 454, 466, 468, 469, 470, 471, 472, 473, 474, 475, 476, 477]
assert len(BS_IDX) == 146

# Mesh eye points: (outer, inner, upper pairs..., lower pairs...)
EYE_A = dict(corners=(33, 133), up=(160, 159, 158), lo=(144, 145, 153))   # image-left eye (subject's right)
EYE_B = dict(corners=(362, 263), up=(385, 386, 387), lo=(380, 374, 373))  # image-right eye (subject's left)

G = {}


def init(models):
    so = ort.SessionOptions()
    so.intra_op_num_threads = 1
    G["yunet"] = cv2.FaceDetectorYN.create(os.path.join(models, "face_detection_yunet_2023mar.onnx"), "", (640, 640), 0.6, 0.3, 50)
    G["mesh"] = ort.InferenceSession(os.path.join(models, "facemesh_v2.onnx"), so, providers=["CPUExecutionProvider"])
    G["bs"] = ort.InferenceSession(os.path.join(models, "blendshapes_v2.onnx"), so, providers=["CPUExecutionProvider"])


def load_upright(path):
    with rawpy.imread(path) as raw:
        flip = raw.sizes.flip
        th = raw.extract_thumb()
    img = cv2.imdecode(np.frombuffer(th.data, np.uint8), cv2.IMREAD_COLOR | cv2.IMREAD_IGNORE_ORIENTATION)
    if flip == 3:
        img = cv2.rotate(img, cv2.ROTATE_180)
    elif flip == 6:
        img = cv2.rotate(img, cv2.ROTATE_90_CLOCKWISE)
    elif flip == 5:
        img = cv2.rotate(img, cv2.ROTATE_90_COUNTERCLOCKWISE)
    return img


def faces_of(img):
    h, w = img.shape[:2]
    s = 1280 / max(w, h)
    small = cv2.resize(img, (round(w * s), round(h * s)), interpolation=cv2.INTER_AREA)
    s2 = 640 / max(small.shape[:2])
    inp = cv2.resize(small, (round(small.shape[1] * s2), round(small.shape[0] * s2)), interpolation=cv2.INTER_LINEAR)
    G["yunet"].setInputSize((inp.shape[1], inp.shape[0]))
    _, f = G["yunet"].detect(inp)
    out = []
    if f is None:
        return out
    k = 1 / (s * s2)
    for r in f:
        box = r[:4] * k
        lm = r[4:14].reshape(5, 2) * k
        out.append((box, lm, float(r[14])))
    return out


def crop_face(img, box, lm, side=256):
    """MediaPipe-style ROI: box centre, square of 1.5 x long side, rotated so the eyes are level."""
    x, y, bw, bh = box
    cx, cy = x + bw / 2, y + bh / 2
    size = max(bw, bh) * 1.5
    (ax, ay), (bx, by) = lm[0], lm[1]
    ang = math.atan2(by - ay, bx - ax)
    # Pre-shrink so the warp samples from roughly side-sized pixels.
    f = min(1.0, 1.5 * side / size)
    if f < 1.0:
        r = size * 0.75 * 1.5
        x0, y0 = int(max(0, cx - r)), int(max(0, cy - r))
        x1, y1 = int(min(img.shape[1], cx + r)), int(min(img.shape[0], cy + r))
        sub = cv2.resize(img[y0:y1, x0:x1], None, fx=f, fy=f, interpolation=cv2.INTER_AREA)
        ox, oy = x0, y0
    else:
        sub, ox, oy, f = img, 0, 0, 1.0
    c, s_ = math.cos(ang), math.sin(ang)
    k = size / side
    # crop (u,v) -> image: [cx,cy] + R * k * ([u,v] - side/2)
    M_img = np.array([[c * k, -s_ * k, cx - (c * k * side / 2) + (s_ * k * side / 2)],
                      [s_ * k, c * k, cy - (s_ * k * side / 2) - (c * k * side / 2)]])
    # into sub's pixels
    M_sub = M_img.copy()
    M_sub[:, :2] *= f
    M_sub[0, 2] = (M_img[0, 2] - ox) * f
    M_sub[1, 2] = (M_img[1, 2] - oy) * f
    crop = cv2.warpAffine(sub, M_sub, (side, side), flags=cv2.INTER_LINEAR | cv2.WARP_INVERSE_MAP, borderMode=cv2.BORDER_CONSTANT)
    return crop, M_img


def ear(p, e):
    a = np.linalg.norm(p[e["corners"][0], :2] - p[e["corners"][1], :2])
    v = np.mean([np.linalg.norm(p[u, :2] - p[l, :2]) for u, l in zip(e["up"], e["lo"])])
    return float(v / max(a, 1e-6))


def run_face(img, box, lm):
    crop, M = crop_face(img, box, lm)
    x = cv2.cvtColor(crop, cv2.COLOR_BGR2RGB).astype(np.float32)[None] / 255.0
    t = time.perf_counter()
    outs = G["mesh"].run(None, {G["mesh"].get_inputs()[0].name: x})
    t_mesh = (time.perf_counter() - t) * 1000
    names = [o.name for o in G["mesh"].get_outputs()]
    d = dict(zip(names, outs))
    lmk = None
    flag = None
    lmk = d["Identity"].reshape(478, 3)
    flag = float(1 / (1 + np.exp(-d["Identity_1"].reshape(-1)[0])))
    # crop px -> image px
    pts = np.c_[lmk[:, :2], np.ones(478)] @ M.T
    t = time.perf_counter()
    bs = G["bs"].run(None, {G["bs"].get_inputs()[0].name: pts[BS_IDX][None].astype(np.float32)})[0].reshape(-1)
    t_bs = (time.perf_counter() - t) * 1000
    bs_crop = G["bs"].run(None, {G["bs"].get_inputs()[0].name: lmk[BS_IDX, :2][None].astype(np.float32)})[0].reshape(-1)
    G["bsdiff"] = float(np.abs(bs - bs_crop).max())
    return crop, lmk, flag, bs, t_mesh, t_bs


EYE_RING = [33, 7, 163, 144, 145, 153, 154, 155, 133, 173, 157, 158, 159, 160, 161, 246,
            362, 382, 381, 380, 374, 373, 390, 249, 263, 466, 388, 387, 386, 385, 384, 398]


def eye_strip(crop, lmk):
    crop = crop.copy()
    big = cv2.resize(crop, (1024, 1024), interpolation=cv2.INTER_CUBIC)
    for j in EYE_RING:
        cv2.circle(big, (int(lmk[j, 0] * 4), int(lmk[j, 1] * 4)), 2, (0, 255, 255), -1)
    crop = big
    lmk = lmk * 4
    ys = lmk[[33, 133, 159, 145, 362, 263, 386, 374, 70, 300], 1]
    xs = lmk[[33, 133, 362, 263], 0]
    y0 = int(max(0, ys.min() - 60)); y1 = int(min(1024, ys.max() + 60))
    x0 = int(max(0, xs.min() - 60)); x1 = int(min(1024, xs.max() + 60))
    s = crop[y0:y1, x0:x1]
    if s.size == 0:
        s = crop
    return cv2.resize(s, (360, max(1, int(360 * s.shape[0] / max(1, s.shape[1])))), interpolation=cv2.INTER_CUBIC)


def one(args):
    path, out = args
    name = os.path.splitext(os.path.basename(path))[0]
    folder = os.path.basename(os.path.dirname(path))
    rows = []
    try:
        t = time.perf_counter()
        img = load_upright(path)
        t_dec = (time.perf_counter() - t) * 1000
        H = img.shape[0]
        for i, (box, lm, sc) in enumerate(faces_of(img)):
            if box[3] / H < 0.02:
                continue
            crop, lmk, flag, bs, tm, tb = run_face(img, box, lm)
            ea, eb = ear(lmk, EYE_A), ear(lmk, EYE_B)
            tag = f"{folder[:6]}_{name}_f{i}"
            strip = eye_strip(crop, lmk)
            cv2.imwrite(os.path.join(out, "eyes", tag + ".jpg"), strip, [cv2.IMWRITE_JPEG_QUALITY, 88])
            cv2.imwrite(os.path.join(out, "faces", tag + ".jpg"), crop, [cv2.IMWRITE_JPEG_QUALITY, 88])
            rows.append([tag, path, i, round(sc, 3), round(box[3] / H, 4), round(flag, 3) if flag is not None else "",
                         round(ea, 4), round(eb, 4)] + [round(float(v), 4) for v in bs] + [round(t_dec), round(tm, 2), round(tb, 2), round(G["bsdiff"], 4)])
    except Exception as e:  # noqa
        print("FAIL", path, e, file=sys.stderr)
    return rows


def main():
    out, models = sys.argv[1], sys.argv[2]
    paths = []
    for a in sys.argv[3:]:
        if a.startswith("@"):
            paths += [l.strip() for l in open(a[1:]) if l.strip()]
        else:
            paths.append(a)
    os.makedirs(os.path.join(out, "eyes"), exist_ok=True)
    os.makedirs(os.path.join(out, "faces"), exist_ok=True)
    workers = int(os.environ.get("WORKERS", "2"))
    with Pool(workers, initializer=init, initargs=(models,)) as p, open(os.path.join(out, "faces.csv"), "w", newline="") as fh:
        w = csv.writer(fh)
        w.writerow(["tag", "path", "i", "score", "h_frac", "flag", "ear_a", "ear_b"] + [f"bs{j}" for j in range(52)] + ["dec_ms", "mesh_ms", "bs_ms", "bs_crop_diff"])
        n = 0
        for rows in p.imap_unordered(one, [(q, out) for q in paths], chunksize=2):
            w.writerows(rows)
            n += 1
            if n % 50 == 0:
                print(n, "frames", flush=True)
                fh.flush()


if __name__ == "__main__":
    main()
