"""Vibrance and Saturation tables for lr_tone: Lightroom's change of HSV saturation by slider value and by the
saturation the pixel had without the slider (mean over the photos). usage: python gen_lr_color.py > color_tables.txt
Reads vibrance_results.txt and saturation_results.txt (measure_color.py output); writes Rust text."""
import re, os, collections, sys

HERE = os.path.dirname(os.path.abspath(__file__))
S_KNOTS = [0.05, 0.15, 0.25, 0.375, 0.575, 0.85]
KNOTS = [-1.0, -0.8, -0.6, -0.4, -0.2, 0.0, 0.2, 0.4, 0.6, 0.8, 1.0]
NB = 6


def measured(slider):
    txt = open(os.path.join(HERE, f"{slider}_results.txt"), encoding="utf-8").read()
    cur = None
    data = collections.defaultdict(lambda: [[] for _ in range(NB)])
    lines = txt.splitlines()
    for i, line in enumerate(lines):
        m = re.match(r"-- \w+ ([+-]\d+)", line)
        if m:
            cur = int(m.group(1))
            parts = re.findall(r"([+-]\d\.\d+)/([+-]\d\.\d+)", lines[i + 1])
            for b, (lr, sl) in enumerate(parts):
                data[cur][b].append(float(lr))
    rows = {}
    for v, bins in data.items():
        rows[v / 100.0] = [sum(b) / len(b) if b else 0.0 for b in bins]
    rows[0.0] = [0.0] * NB
    return rows


def extend(rows):
    neg = sorted([v for v in rows if v < 0], reverse=True)
    pos = sorted([v for v in rows if v > 0])
    def ext(a, b, target):
        return [rows[b][i] + (rows[b][i] - rows[a][i]) * (target - b) / (b - a) for i in range(NB)]
    # Measured +-100 rows (batch H, #543's ends) are kept; an end with no export is extrapolated as before.
    if -1.0 not in rows:
        rows[-1.0] = ext(neg[-2], neg[-1], -1.0)
    if 1.0 not in rows:
        rows[1.0] = ext(pos[-2], pos[-1], 1.0)
    # a saturation cannot go below zero: the most a pixel can lose is what it has
    for i, s in enumerate(S_KNOTS):
        rows[-1.0][i] = max(rows[-1.0][i], -s)
    # More of the slider is never less saturation (lr_tone's test): the measured +100 row of the most saturated bin can
    # read a little under the +80 row (a pixel near full saturation has no room, and two photos make the mean), so the
    # row is held at the one before it there, and the same going down.
    order = sorted(rows)
    zero = order.index(0.0)
    for a, b in zip(order[zero:], order[zero + 1:]):
        rows[b] = [max(x, y) for x, y in zip(rows[b], rows[a])]
    for a, b in zip(order[zero::-1], order[zero - 1::-1]):
        rows[b] = [min(x, y) for x, y in zip(rows[b], rows[a])]
    return rows


def resample(rows):
    vs = sorted(rows)
    out = []
    for k in KNOTS:
        k = round(k, 2)
        lo = max(v for v in vs if v <= k + 1e-9)
        hi = min(v for v in vs if v >= k - 1e-9)
        if hi == lo:
            out.append(list(rows[lo]))
        else:
            t = (k - lo) / (hi - lo)
            out.append([rows[lo][i] * (1 - t) + rows[hi][i] * t for i in range(NB)])
    return out


def flat(slider):
    ext = extend(measured(slider))
    if slider == "saturation":
        ext[-1.0] = [-s for s in S_KNOTS]  # Lightroom's Saturation -100 is monochrome: every pixel loses what it has
    rows = resample(ext)
    out = [x for r in rows for x in (r + [r[-1]] * (9 - NB))]
    if slider == "saturation":
        # -100 over all nine columns, the padded ones included: a pixel of saturation .95 loses .95
        out[0:9] = [-k for k in S_KNOTS + [0.9, 0.95, 1.0]]
    return out


if __name__ == "__main__":
    for s in ("vibrance", "saturation"):
        f = flat(s)
        print(s.upper())
        for i in range(0, len(f), 9):
            print("    " + ", ".join(f"{x:.5f}" for x in f[i:i + 9]) + ",")
