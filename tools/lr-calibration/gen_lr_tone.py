"""Regenerate crates/pipeline/src/lr_tone.rs and the table block of pipeline_common.wgsl from the measurements.

usage: python gen_lr_tone.py <repo root>
Reads <slider>_results.txt (Lightroom's effect by value and tone, mean over the photos) for each slider, extends
each to -100/+100 by the slope of the last two measured rows, resamples to the shared value knots, and writes the
tables as Rust and WGSL text. The text of lr_tone.rs below the tables is kept; only the tables are replaced."""
import re, sys, collections, os

HERE = os.path.dirname(os.path.abspath(__file__))
SLIDERS = ["blacks", "shadows", "highlights", "whites", "contrast"]
COLOR = ["vibrance", "saturation"]
BINS = [(0, 16), (16, 32), (32, 64), (64, 96), (96, 128), (128, 160), (160, 192), (192, 224), (224, 256)]
KNOTS = [-1.0, -0.8, -0.6, -0.4, -0.2, 0.0, 0.2, 0.4, 0.6, 0.8, 1.0]
NT = len(BINS)


def measured(slider):
    txt = open(os.path.join(HERE, f"{slider}_results.txt"), encoding="utf-8").read()
    cur = None
    data = collections.defaultdict(lambda: collections.defaultdict(list))
    for line in txt.splitlines():
        m = re.match(r"-- \w+ ([+-]\d+)", line)
        if m:
            cur = int(m.group(1)); continue
        if cur is not None and re.match(r"\s+\d+-\s*\d+:", line):
            for lo, hi, a, b in re.findall(r"(\d+)-\s*(\d+):\s*([+-][\d.]+)/\s*([+-][\d.]+)", line):
                data[cur][(int(lo), int(hi))].append(float(a))
    rows = {}
    for v in data:
        r = [sum(data[v][b]) / len(data[v][b]) if b in data[v] else None for b in BINS]
        for i, x in enumerate(r):
            if x is None:
                r[i] = next((r[j] for j in range(i + 1, NT) if r[j] is not None), 0.0)
        rows[v / 100.0] = r
    rows[0.0] = [0.0] * NT
    return rows


def extend(rows):
    vs = sorted(rows)
    neg = [v for v in vs if v < 0]
    pos = [v for v in vs if v > 0]
    def ext(a, b, target):  # slope between the two outermost measured rows on one side
        return [rows[b][i] + (rows[b][i] - rows[a][i]) * (target - b) / (b - a) for i in range(NT)]
    # The +-100 rows are measured now (batch H, #543's ends); only a slider with no export at an end is extrapolated
    # from the slope of its last two measured rows, as the first fit had to do for every slider.
    if -1.0 not in rows:
        rows[-1.0] = ext(sorted(neg, reverse=True)[-2], sorted(neg, reverse=True)[-1], -1.0)
    if 1.0 not in rows:
        rows[1.0] = ext(pos[-2], pos[-1], 1.0)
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
            out.append([rows[lo][i] * (1 - t) + rows[hi][i] * t for i in range(NT)])
    return out


def flat(slider):
    return [x / 255.0 for row in resample(extend(measured(slider))) for x in row]


def fmt(xs, plus):
    s = []
    for x in xs:
        t = f"{x:.5f}"
        s.append(t)
    lines = [", ".join(s[i:i + NT]) for i in range(0, len(s), NT)]
    return "\n".join("    " + l + "," for l in lines)


def main(root):
    import gen_lr_color
    tables = {s: flat(s) for s in SLIDERS}
    for c in COLOR:
        tables[c] = gen_lr_color.flat(c)
    ALL = SLIDERS + COLOR
    # ---- Rust: the whole file, from the template
    rs_path = os.path.join(root, "crates", "pipeline", "src", "lr_tone.rs")
    NL = chr(10)
    body = "pub const VALUE_KNOTS: [f32; %d] = [%s];" % (len(KNOTS), ", ".join(f"{k:.1f}" for k in KNOTS)) + NL + NL
    body += "/// One slider's effect: `VALUE_KNOTS.len()` rows of `TONE_KNOTS.len()` columns." + NL
    body += "pub struct Effect {" + NL + "    pub rows: [f32; %d]," % (len(KNOTS) * NT) + NL + "}" + NL + NL
    for s in ALL:
        body += "pub const %s: Effect = Effect {" % s.upper() + NL + "    rows: [" + NL + fmt(tables[s], False) + NL + "    ]," + NL + "};" + NL + NL
    rs = open(os.path.join(HERE, "lr_tone_template.rs"), encoding="utf-8").read().replace("%TABLES%", body)
    open(rs_path, "w", encoding="utf-8", newline="").write(rs.replace(chr(13) + NL, NL).replace(NL, chr(13) + NL))
    print("tables:", {s: len(t) for s, t in tables.items()})


main(sys.argv[1])
