"""Saturation and Vibrance: Lightroom's effect vs Storylight's (todo #543). usage: python measure_color.py <slider>
For each value: mean HSV saturation of the picture (pixels with max channel >= 24) and the change of saturation
by the saturation the pixel had without the slider (bins), Lightroom vs Storylight. Central 60% of the frame."""
import os, sys
import numpy as np
from PIL import Image
from sliders import PHOTOS
ROOT = os.path.join(os.path.expanduser("~"), "storylight-wt", "_pictures")
LR = os.path.join(ROOT, "lr-compare2", "lr_small")
SL = os.path.join(ROOT, "calib543", os.environ.get("SLDIR", "sl"))
BINS = [(0.0, 0.1), (0.1, 0.2), (0.2, 0.3), (0.3, 0.45), (0.45, 0.7), (0.7, 1.01)]


def load(p):
    a = np.asarray(Image.open(p).convert("RGB"), dtype=np.float64)
    h, w = a.shape[:2]
    return a[int(h * .2):int(h * .8), int(w * .2):int(w * .8)]


def sat(a):
    mx, mn = a.max(-1), a.min(-1)
    return np.where(mx > 0, (mx - mn) / np.maximum(mx, 1e-9), 0.0), mx


def main():
    slider = sys.argv[1]
    rows = {}
    for photo, info in PHOTOS.items():
        if slider not in info:
            continue
        lr0 = load(os.path.join(LR, info["zero"] + ".png"))
        sl0 = load(os.path.join(SL, photo, slider, f"{slider}_+000.png"))
        s_l0, m_l0 = sat(lr0); s_s0, m_s0 = sat(sl0)
        print("=" * 90)
        print(f"{photo} {slider}: mean saturation without the slider  LR {s_l0[m_l0 >= 24].mean():.3f}  SL {s_s0[m_s0 >= 24].mean():.3f}")
        for v, stem in sorted(info[slider].items()):
            if not os.path.exists(os.path.join(SL, photo, slider, f"{slider}_{v:+04d}.png")):
                continue  # a value Storylight was not rendered at (the +-100 ends of #543 only)
            lr = load(os.path.join(LR, stem + ".png")); sl = load(os.path.join(SL, photo, slider, f"{slider}_{v:+04d}.png"))
            s_l, _ = sat(lr); s_s, _ = sat(sl)
            ml, ms = m_l0 >= 24, m_s0 >= 24
            parts = []
            for lo, hi in BINS:
                a = ml & (s_l0 >= lo) & (s_l0 < hi); b = ms & (s_s0 >= lo) & (s_s0 < hi)
                if a.sum() < 100 or b.sum() < 100:
                    parts.append(f"{lo:.2f}-{hi:.2f}:    n/a   ")
                else:
                    parts.append(f"{lo:.2f}-{hi:.2f}: {(s_l - s_l0)[a].mean():+.3f}/{(s_s - s_s0)[b].mean():+.3f}")
            print(f"-- {slider} {v:+d}  mean sat change  LR {(s_l[ml].mean() - s_l0[ml].mean()):+.3f}  SL {(s_s[ms].mean() - s_s0[ms].mean()):+.3f}   by saturation without the slider (LR/SL):")
            print("     " + "  ".join(parts))


main()
