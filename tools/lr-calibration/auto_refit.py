"""#734: which image statistic, if any, predicts each of Lightroom's Auto sliders better than their median? Leave-one-out.

    python tools/lr-calibration/auto_refit.py <auto_fit output.txt> [cand.tsv]

Reads the `LR:` and `STATS` lines examples/auto_fit.rs prints. For each slider it compares, by leave-one-out mean absolute error:
the median of the others (today's recipe), a line on each single statistic, and (Exposure only) the current line through
logmean. Writes cand.tsv (one line per photo: the export's name and the eight slider values) from the best model that beats the
median by at least MARGIN of the slider's spread, for `auto_fit <set> cand.tsv` to score in dE.
"""
import re
import sys
import statistics

SLIDERS = ["exposure", "contrast", "highlights", "shadows", "whites", "blacks", "vibrance", "saturation"]
MARGIN = 0.10  # a model must cut the leave-one-out error by this share to replace the median


def read(path):
    raw = open(path, "rb").read()
    text = raw.decode("utf-16", "replace") if raw[:2] in (b"\xff\xfe", b"\xfe\xff") else raw.decode("utf-8", "replace")
    names, stats, lr, order = None, {}, {}, []
    last = None
    for line in text.splitlines():
        if line.startswith("STATNAMES"):
            names = line.split("\t")[1:]
        elif line.startswith("STATS\t"):
            f = line.split("\t")
            stats[f[1]] = [float(v) for v in f[2:]]
            order.append(f[1])
        elif line.startswith("    LR:"):
            m = re.match(r"\s*LR: exp ([+-][\d.]+) con ([+-][\d.]+) hi ([+-][\d.]+) sh ([+-][\d.]+) wh ([+-][\d.]+) bl ([+-][\d.]+) vib ([+-][\d.]+) sat ([+-][\d.]+)", line)
            lr[order[-1]] = [float(v) for v in m.groups()]
    return names, order, stats, lr


def line_fit(x, y):
    n = len(x)
    mx, my = sum(x) / n, sum(y) / n
    sxx = sum((a - mx) ** 2 for a in x)
    b = sum((a - mx) * (c - my) for a, c in zip(x, y)) / sxx if sxx > 1e-9 else 0.0
    return my - b * mx, b


def loo(xs, ys, model):
    """Leave-one-out predictions of `model` ('median' or ('line', stat index))."""
    out = []
    for i in range(len(ys)):
        ty = ys[:i] + ys[i + 1:]
        if model == "median":
            out.append(statistics.median(ty))
        else:
            k = model[1]
            tx = [x[k] for x in xs[:i] + xs[i + 1:]]
            a, b = line_fit(tx, ty)
            out.append(a + b * xs[i][k])
    return out


def mae(p, y):
    return sum(abs(a - b) for a, b in zip(p, y)) / len(y)


def main(path, out=None):
    names, order, stats, lr = read(path)
    cols = ["logmean"] + names[1:]
    xs = [stats[o] for o in order]
    pred = {o: [0.0] * 8 for o in order}
    for s, label in enumerate(SLIDERS):
        ys = [lr[o][s] for o in order]
        base = mae(loo(xs, ys, "median"), ys)
        scored = sorted((mae(loo(xs, ys, ("line", k)), ys), c) for k, c in enumerate(cols))
        best_err, best = scored[0]
        spread = max(ys) - min(ys)
        use = best_err < base * (1 - MARGIN)
        print(f"{label:<11} median err {base:7.3f} (spread {spread:6.2f}) | best line on {best:<8} err {best_err:7.3f} ({100 * (1 - best_err / base):+.0f}%) | next {scored[1][1]} {scored[1][0]:.3f} {'-> USE' if use else '-> keep the median'}")
        p = loo(xs, ys, ("line", cols.index(best))) if use else loo(xs, ys, "median")
        for o, v in zip(order, p):
            pred[o][s] = v
    if out:
        with open(out, "w", encoding="utf-8") as fh:
            for o in order:
                fh.write(o + "\t" + "\t".join("%.3f" % v for v in pred[o]) + "\n")
        print("wrote", out)


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2] if len(sys.argv) > 2 else None)
