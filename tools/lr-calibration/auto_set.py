"""#734: the fit set for Auto, built from the tags in JW's Lightroom exports (not from their names).

    SLCAT=<read-only copy of catalog.slcat> python tools/lr-calibration/auto_set.py <out_dir>

Reads every JPEG in lr-export, and from its crs: tags takes the white balance mode and the eight sliders. Each export is one of:
  zero       every slider 0
  default    JW's default look (Contrast +10, Highlights -10, Shadows +15, Whites -10, Blacks -20, Vibrance +10)
  probe      one or two sliders moved (his slider sweeps and single-slider tests)
  auto       Lightroom's Auto: five or more of the seven Light and Colour sliders moved, and not the default look
and, for the Auto ones, whether the white balance was As Shot or Auto ("Auto WB + Auto").
Writes <out_dir>/exports.tsv (all of them) and <out_dir>/auto_as_shot.tsv in examples/auto_fit.rs's format
(raw path, export, Exposure Contrast Highlights Shadows Whites Blacks Vibrance Saturation) for the Auto-as-shot ones whose raw
the catalog knows. The raw is found by its RawFileName and capture time (frame numbers repeat across folders). The catalog
stores captured_at as UTC, so the match allows whole-hour offsets. Never touches the live catalog; use a copy.
"""
import datetime
import glob
import os
import re
import sqlite3
import sys

D = os.environ.get("LREXPORT", os.path.join(os.path.expanduser("~"), "storylight-wt", "_pictures", "lr-export"))
SLIDERS = ["Exposure2012", "Contrast2012", "Highlights2012", "Shadows2012", "Whites2012", "Blacks2012", "Vibrance", "Saturation"]
DEFAULT_LOOK = [0, 10, -10, 15, -10, -20, 10, 0]


def packet(path):
    b = open(path, "rb").read(1_000_000)
    i = b.find(b"<x:xmpmeta")
    j = b.rfind(b"</x:xmpmeta>")
    return b[i:j].decode("utf-8", "replace") if i >= 0 and j > 0 else ""


def tag(x, k):
    m = re.search(r'crs:%s="([^"]*)"' % k, x)
    return m.group(1) if m else None


def exif_time(path):
    from PIL import Image
    ex = Image.open(path).getexif().get_ifd(0x8769)
    dt = ex.get(0x9003)
    return datetime.datetime.strptime(dt, "%Y:%m:%d %H:%M:%S") if dt else None


PHOTOS = os.environ.get("PHOTOS")  # the folder of the shoots (year/shoot/file); unset: no look on disk


def on_disk(raw, when):
    """The raw by name and by its sidecar's capture time, for shoots the catalog copy does not hold (frame numbers repeat)."""
    out, unchecked = [], []
    if not PHOTOS:
        print(f"set PHOTOS to the folder of the shoots to look for {raw} on disk")
        return out
    for p in glob.glob(PHOTOS + "/*/*/*"):
        if os.path.basename(p).lower() != raw.lower():
            continue
        side = os.path.splitext(p)[0] + ".xmp"
        if not os.path.exists(side):
            unchecked.append(p.replace("\\", "/"))  # no sidecar to read the time from
            continue
        m = re.search(r'DateTimeOriginal="(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)([+-]\d\d):?(\d\d)?', open(side, encoding="utf-8", errors="replace").read())
        if not m:
            continue
        naive = datetime.datetime.strptime(m.group(1), "%Y-%m-%dT%H:%M:%S")
        off = datetime.timedelta(hours=int(m.group(2)), minutes=int(m.group(3) or 0) * (-1 if m.group(2)[0] == "-" else 1))
        # the sidecar may hold the local time or the UTC time with the offset written beside it: either is the shot
        if when in (naive, naive + off):
            out.append(p.replace("\\", "/"))
    return out or (unchecked if len(unchecked) == 1 and not out else [])  # a raw with no sidecar, if its name is the only one


def classify(v):
    if all(abs(a) < 1e-9 for a in v):
        return "zero"
    if all(abs(a - b) < 1e-9 for a, b in zip(v, DEFAULT_LOOK)):
        return "default"
    if sum(1 for a in v[1:7] + v[7:] if abs(a) > 1e-9) < 5:
        return "probe"
    return "auto"


# Not Lightroom's Auto although the tags look like it: JW's own sliders on _T1A2651, and a flipped frame (the render would be stretched).
NOT_AUTO = ("sliders by jw", "flip")


def main(out):
    os.makedirs(out, exist_ok=True)
    db = sqlite3.connect("file:%s?mode=ro" % os.environ["SLCAT"].replace("\\", "/"), uri=True)
    rows = []
    for f in sorted(glob.glob(os.path.join(D, "*.jpg"))):
        x = packet(f)
        vals = [tag(x, k) for k in SLIDERS]
        if any(v is None for v in vals):
            rows.append(dict(file=os.path.basename(f), kind="no-tags"))
            continue
        v = [float(s) for s in vals]
        raw = tag(x, "RawFileName")
        if raw and not raw.lower().endswith((".cr3", ".cr2", ".dng", ".nef", ".arw", ".raf", ".orf", ".rw2")):
            rows.append(dict(file=os.path.basename(f), kind="not-a-raw", wb=tag(x, "WhiteBalance"), paths=[]))  # a camera JPEG: no raw to fit
            continue
        when = exif_time(f)
        paths = []
        if raw and when:
            ts = int((when - datetime.datetime(1970, 1, 1)).total_seconds())
            paths = [r[0] for r in db.execute("select path, captured_at from photos where lower(filename)=lower(?)", (raw,)).fetchall()
                     if abs(r[1] - ts) <= 14 * 3600 and (r[1] - ts) % 3600 <= 2]
        if raw and when and not paths:
            paths = on_disk(raw, when)
        rows.append(dict(file=os.path.basename(f), kind=classify(v), wb=tag(x, "WhiteBalance"), lens=tag(x, "LensProfileEnable"),
                         temp=tag(x, "Temperature"), tint=tag(x, "Tint"), vals=v, raw=raw, when=str(when), paths=paths))
    with open(os.path.join(out, "exports.tsv"), "w", encoding="utf-8") as fh:
        for r in rows:
            fh.write("\t".join(str(r.get(k, "")) for k in ["file", "kind", "wb", "lens", "temp", "tint", "raw", "when", "vals", "paths"]) + "\n")
    n = 0
    with open(os.path.join(out, "auto_as_shot.tsv"), "w", encoding="utf-8") as fh:
        for r in rows:
            if r["kind"] == "auto" and r.get("wb") == "As Shot" and len(r["paths"]) == 1 and not any(w in r["file"] for w in NOT_AUTO):
                fh.write("\t".join([r["paths"][0], os.path.join(D, r["file"]).replace("\\", "/")] + ["%g" % a for a in r["vals"]]) + "\n")
                n += 1
    # Auto WB pairs (#734): per raw, Lightroom's Auto WB + Auto export, one export that shows the as-shot cast (an Auto As Shot one if there is
    # one, else the default look or zeroed), the Auto WB export's eight sliders, then the scene facts (ISO, f-number, shutter s, local hour).
    by_raw = {}
    for r in rows:
        if r.get("paths") and len(r["paths"]) == 1 and r["kind"] in ("auto", "default", "zero"):
            by_raw.setdefault(r["paths"][0], []).append(r)
    npair = 0
    with open(os.path.join(out, "auto_wb_pairs.tsv"), "w", encoding="utf-8") as fh:
        for raw, rs in by_raw.items():
            wb = [r for r in rs if r["kind"] == "auto" and r["wb"] == "Auto"]
            shot = [r for r in rs if r["wb"] == "As Shot"]
            if not wb or not shot or any(w in wb[0]["file"] for w in NOT_AUTO):
                continue
            shot.sort(key=lambda r: ("auto", "default", "zero").index(r["kind"]))
            from PIL import Image
            ex = Image.open(os.path.join(D, wb[0]["file"])).getexif().get_ifd(0x8769)
            facts = [ex.get(0x8827), float(ex.get(0x829D) or 0), float(ex.get(0x829A) or 0), wb[0]["when"][11:13]]
            fh.write("\t".join([raw, os.path.join(D, shot[0]["file"]).replace("\\", "/"), os.path.join(D, wb[0]["file"]).replace("\\", "/")]
                               + ["%g" % a for a in wb[0]["vals"]] + [str(shot[0]["kind"]), wb[0]["temp"] + "/" + wb[0]["tint"]] + [str(f) for f in facts]) + "\n")
            npair += 1
    print("Auto WB pairs:", npair)
    kinds = {}
    for r in rows:
        k = (r["kind"], r.get("wb"))
        kinds[k] = kinds.get(k, 0) + 1
    print(kinds)
    print("auto, as shot, raw found:", n)
    print("auto, as shot, raw NOT found:", [r["file"] for r in rows if r["kind"] == "auto" and r.get("wb") == "As Shot" and len(r["paths"]) != 1])


if __name__ == "__main__":
    main(sys.argv[1])
