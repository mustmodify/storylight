import re, sys, collections
txt = sys.stdin.read()
cur = None
data = collections.defaultdict(lambda: collections.defaultdict(list))
pct = collections.defaultdict(lambda: collections.defaultdict(list))
mode = None
for line in txt.splitlines():
    m = re.match(r'-- \w+ ([+-]\d+)', line)
    if m: cur = int(m.group(1)); continue
    if cur is not None and line.strip().startswith("Lightroom"):
        mode = "lr"; pct[cur]["lr"].append([float(x) for x in re.findall(r'[+-]\d+\.\d', line)])
    if cur is not None and line.strip().startswith("Storylight"):
        pct[cur]["sl"].append([float(x) for x in re.findall(r'[+-]\d+\.\d', line)])
    if cur is not None and re.match(r'\s+\d+-\s*\d+:', line):
        for lo, hi, a, b in re.findall(r'(\d+)-\s*(\d+):\s*([+-][\d.]+)/\s*([+-][\d.]+)', line):
            data[cur][(int(lo), int(hi))].append((float(a), float(b)))
bins = sorted({k for v in data.values() for k in v})
print("tone bin (display level of the zero render), mean over photos: Lightroom / Storylight effect in display levels")
print("tone bin   " + "".join(f"{'v=' + ('%+d' % v):>17}" for v in sorted(data)))
for b in bins:
    row = ""
    for v in sorted(data):
        if b in data[v]:
            xs = data[v][b]
            row += f"{sum(x for x, _ in xs)/len(xs):+9.1f}/{sum(y for _, y in xs)/len(xs):+7.1f}"
        else:
            row += " " * 17
    print(f"{b[0]:3d}-{b[1]:3d}    " + row)
