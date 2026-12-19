"""Lightroom's effect of ONE slider against Storylight's, per photo and value (todo #543).

usage: python measure_slider.py <slider> [photo ...]
Effect = render(value) - render(0) in display levels, per pixel, binned by the zero render's luma (the central 60% of
the frame), and the luma percentiles p2..p98. Lightroom's exports are lr_small (1024 px long edge); Storylight's are
the slider_strips renders of the same raw at the same size (all other sliders 0, the default look on)."""
import os, sys
import numpy as np
from PIL import Image

ROOT = os.path.join(os.path.expanduser("~"), "storylight-wt", "_pictures")
LR = os.path.join(ROOT, "lr-compare2", "lr_small")
SL = os.path.join(ROOT, "calib543", os.environ.get("SLDIR", "sl"))
PCTS = [2, 10, 25, 50, 75, 90, 98]
BINS = [0, 16, 32, 64, 96, 128, 160, 192, 224, 256]

from sliders import PHOTOS


def load(p):
    return np.asarray(Image.open(p).convert("RGB"), dtype=np.float64)


def luma(a):
    return 0.2126 * a[..., 0] + 0.7152 * a[..., 1] + 0.0722 * a[..., 2]


def central(a, f=float(os.environ.get("CENTRAL", "0.6"))):
    h, w = a.shape[:2]
    y0, y1, x0, x1 = int(h * (1 - f) / 2), int(h * (1 + f) / 2), int(w * (1 - f) / 2), int(w * (1 + f) / 2)
    return a[y0:y1, x0:x1]


def sl_file(photo, slider, v):
    return os.path.join(SL, photo, slider, f"{slider}_{v:+04d}.png")


def main():
    slider = sys.argv[1]
    photos = sys.argv[2:] or list(PHOTOS)
    out = []
    for photo in photos:
        info = PHOTOS[photo]
        if slider not in info:
            continue
        if not os.path.exists(sl_file(photo, slider, 0)):
            continue  # no Storylight render of this photo in this folder (the ends run renders bird and huntsp only)
        lr0 = central(load(os.path.join(LR, info["zero"] + ".png")))
        sl0 = central(load(sl_file(photo, slider, 0)))
        if lr0.shape != sl0.shape:
            out.append(f"{photo}: size mismatch LR {lr0.shape} vs SL {sl0.shape}")
            continue
        out.append("=" * 100)
        out.append(f"{photo}  {slider}   (zero renders: LR p10/p50/p90 = {np.percentile(luma(lr0),10):.1f}/{np.percentile(luma(lr0),50):.1f}/{np.percentile(luma(lr0),90):.1f}   SL = {np.percentile(luma(sl0),10):.1f}/{np.percentile(luma(sl0),50):.1f}/{np.percentile(luma(sl0),90):.1f})")
        l0_default, s0 = luma(lr0), luma(sl0)
        for v, stem in sorted(info[slider].items()):
            if not os.path.exists(sl_file(photo, slider, v)):
                continue  # a value Storylight was not rendered at (only the +-100 ends, for the after run of #543's ends)
            lr = central(load(os.path.join(LR, stem + ".png")))
            sl = central(load(sl_file(photo, slider, v)))
            l, s = luma(lr), luma(sl)
            # The +-100 exports were made with the lens corrections off (batch H): measure them against the lens-off
            # zeroed export of the same raw when there is one (`zero_end`), so the lens gain does not count as the slider.
            l0 = luma(central(load(os.path.join(LR, info["zero_end"] + ".png")))) if abs(v) == 100 and "zero_end" in info else l0_default
            pl = np.array([np.percentile(l, p) - np.percentile(l0, p) for p in PCTS])
            ps = np.array([np.percentile(s, p) - np.percentile(s0, p) for p in PCTS])
            out.append(f"-- {slider} {v:+d}")
            out.append("   percentile effect (render(v) - render(0))      " + "".join(f"{'p'+str(p):>8}" for p in PCTS))
            out.append("   Lightroom                                       " + "".join(f"{x:+8.1f}" for x in pl))
            out.append("   Storylight                                      " + "".join(f"{x:+8.1f}" for x in ps))
            out.append("   SL - LR                                         " + "".join(f"{x:+8.1f}" for x in ps - pl))
            rows = []
            for lo, hi in zip(BINS[:-1], BINS[1:]):
                m = (l0 >= lo) & (l0 < hi)
                ms = (s0 >= lo) & (s0 < hi)
                if m.sum() < 50 or ms.sum() < 50:
                    continue
                rows.append((lo, hi, 100 * m.mean(), (l - l0)[m].mean(), (s - s0)[ms].mean()))
            out.append("   by tone of the zero render (bin, %pix, LR d, SL d, ratio SL/LR):")
            out.append("      " + "  ".join(f"{lo:3d}-{hi:3d}: {pl_:+6.1f}/{ps_:+6.1f}" for lo, hi, _, pl_, ps_ in rows))
    print("\n".join(out))


main()
