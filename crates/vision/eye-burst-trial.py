"""Eye-state trial, part 2: tell lowered lids from closed eyes by the burst and
the head's tilt (docs/design/eye-state-trial.md, "Burst and head tilt").

Usage (the trial's venv, see eye-state-trial.md):
  python eye-burst-trial.py gather <trial dir> <models dir>
      For every frame within 15 s of a labelled face's frame (labelled.csv,
      faces_all.csv in <trial dir>), writes captures.csv (each trial frame's
      EXIF capture time) and burst_faces.csv (each face: box, mesh confidence,
      blink and look-down values, head pitch) into <trial dir>.
  python eye-burst-trial.py eval <trial dir> [gap run pitch]
      The per-frame rule and the burst rule on the labelled faces, with the
      chosen constants (gap 1 s, run 3, pitch 8) or the ones given, and a
      sweep of the alternatives.
"""
import collections
import csv
import datetime
import importlib.util
import itertools
import math
import os
import re
import sys
from multiprocessing import Pool

HERE = os.path.dirname(os.path.abspath(__file__))
WINDOW = 15.0
MESH, BLINK = 0.5, 0.5
DATE = re.compile(rb"(20\d\d):(\d\d):(\d\d) (\d\d):(\d\d):(\d\d)")


def trial_module():
    spec = importlib.util.spec_from_file_location("et", os.path.join(HERE, "eye-trial.py"))
    et = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(et)
    return et


ET = None


def capture(path):
    with open(path, "rb") as f:
        m = DATE.search(f.read(200000))
    return datetime.datetime(*(int(x) for x in m.groups())).timestamp() if m else ""


def pitch_of(l):
    up = l[152] - l[10]
    return math.degrees(math.atan2(up[2], up[1]))


def faces_in(path):
    rows = []
    try:
        img = ET.load_upright(path)
        H, W = img.shape[:2]
        for i, (box, lm, sc) in enumerate(ET.faces_of(img)):
            if box[3] / H < 0.02:
                continue
            _, lmk, flag, bs, _, _ = ET.run_face(img, box, lm)
            x, y, w, h = box
            rows.append([path, i, round(sc, 3), round(x / W, 4), round(y / H, 4), round((x + w) / W, 4), round((y + h) / H, 4), round(h / H, 4),
                         round(flag, 3), round(float(bs[9]), 4), round(float(bs[10]), 4), round(float(bs[11]), 4), round(float(bs[12]), 4), round(pitch_of(lmk), 2)])
    except Exception as e:  # noqa
        print("FAIL", path, e, file=sys.stderr)
    return rows


def init(models):
    global ET
    ET = trial_module()
    ET.init(models)


def gather(trial, models):
    allr = list(csv.DictReader(open(os.path.join(trial, "faces_all.csv"))))
    paths = sorted({r["path"] for r in allr})
    caps = {p: capture(p) for p in paths}
    with open(os.path.join(trial, "captures.csv"), "w", newline="") as fh:
        w = csv.writer(fh)
        w.writerow(["path", "t"])
        w.writerows(caps.items())
    bytag = {r["tag"]: r for r in allr}
    want = set()
    for l in csv.DictReader(open(os.path.join(trial, "labelled.csv"))):
        p = bytag[l["tag"]]["path"]
        want |= {q for q, t in caps.items() if t != "" and os.path.dirname(q) == os.path.dirname(p) and abs(t - caps[p]) <= WINDOW}
    with Pool(2, initializer=init, initargs=(models,)) as pool, open(os.path.join(trial, "burst_faces.csv"), "w", newline="") as fh:
        w = csv.writer(fh)
        w.writerow(["path", "i", "score", "x1", "y1", "x2", "y2", "h_frac", "flag", "blinkL", "blinkR", "downL", "downR", "pitch"])
        for rows in pool.imap_unordered(faces_in, sorted(want), chunksize=4):
            w.writerows(rows)


def lowered(f):
    return f["flag"] >= MESH and max(f["blinkL"], f["blinkR"]) >= BLINK


def judged(fs):
    c = [f for f in fs.values() if f["score"] >= 0.75 and f["h_frac"] >= 0.04]
    return max(c, key=lambda f: f["h_frac"]) if c else None


def evaluate(trial, gap, run_len, pitch, show=False):
    caps = {r["path"]: float(r["t"]) for r in csv.DictReader(open(os.path.join(trial, "captures.csv"))) if r["t"]}
    faces = collections.defaultdict(dict)
    for r in csv.DictReader(open(os.path.join(trial, "burst_faces.csv"))):
        faces[r["path"]][int(r["i"])] = {k: (v if k == "path" else float(v)) for k, v in r.items()}
    allr = {r["tag"]: r for r in csv.DictReader(open(os.path.join(trial, "faces_all.csv")))}
    order = collections.defaultdict(list)
    for q, t in caps.items():
        if q in faces:
            order[os.path.dirname(q)].append((t, os.path.basename(q), q))
    for v in order.values():
        v.sort()
    pos = {q: (d, i) for d, v in order.items() for i, (_, _, q) in enumerate(v)}

    def state(q):
        f = judged(faces[q])
        return None if f is None or f["flag"] < MESH else lowered(f)

    out = collections.Counter()
    for l in csv.DictReader(open(os.path.join(trial, "labelled.csv"))):
        p = allr[l["tag"]]["path"]
        me = faces[p][int(allr[l["tag"]]["i"])]
        if not lowered(me):
            called, why = False, "open"
        else:
            d, i = pos[p]
            v = order[d]
            run, read = 1, 0
            for step in (-1, 1):
                j, t = i, v[i][0]
                while True:
                    j += step
                    if j < 0 or j >= len(v) or abs(v[j][0] - t) > gap:
                        break
                    t = v[j][0]
                    s = state(v[j][2])
                    if s is None:
                        continue
                    read += 1
                    if s:
                        run += 1
                    else:
                        break
            if read and run >= run_len:
                called, why = False, "held"
            elif read:
                called, why = True, "blink"
            elif me["pitch"] >= pitch:
                called, why = False, "looking down"
            else:
                called, why = True, "alone, closed"
        if show and why != "open":
            print(l["label"], l["tag"], why, "pitch %.1f" % me["pitch"])
        if called:
            out[l["label"]] += 1
        out["closed"] += l["label"] == "C"
    n = out["C"] + out["D"] + out["O"] + out["U"]
    return dict(called=n, closed=out["C"], looking_down=out["D"], open=out["O"], not_face=out["U"],
                precision=round(out["C"] / n, 2) if n else None, recall=round(out["C"] / out["closed"], 2))


if __name__ == "__main__":
    if sys.argv[1] == "gather":
        gather(sys.argv[2], sys.argv[3])
    else:
        trial = sys.argv[2]
        g, r, p = (float(sys.argv[3]), int(sys.argv[4]), float(sys.argv[5])) if len(sys.argv) > 5 else (1, 3, 8)
        print("per frame:", evaluate(trial, -1, 99, 999))
        print("burst + tilt:", evaluate(trial, g, r, p, show=True))
        for g2, r2, p2 in itertools.product([1, 2, 3, 5], [2, 3, 4], [5, 8, 10, 999]):
            print(g2, r2, p2, evaluate(trial, g2, r2, p2))
