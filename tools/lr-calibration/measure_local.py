"""Clarity and Dehaze: Lightroom's effect vs Storylight's on the one photo that has the exports (todo #543).
Local contrast = std of (luma - Gaussian blur of luma) at three scales, relative to the zero render, plus the luma
percentile change; central 60% of the frame."""
import os, sys
import numpy as np
from PIL import Image, ImageFilter
from sliders import PHOTOS
ROOT = os.path.join(os.path.expanduser("~"), "storylight-wt", "_pictures")
LR = os.path.join(ROOT, "lr-compare2", "lr_small")
SL = os.path.join(ROOT, "calib543", os.environ.get("SLDIR", "sl_after"))
def load_l(p):
    a = Image.open(p).convert("RGB")
    l = a.convert("L")
    return l
def crop(a):
    h, w = a.shape[:2]
    return a[int(h*.2):int(h*.8), int(w*.2):int(w*.8)]
def hp_std(img, sigma):
    b = np.asarray(img.filter(ImageFilter.GaussianBlur(sigma)), dtype=np.float64)
    a = np.asarray(img, dtype=np.float64)
    return crop(a - b).std()
def pct(img):
    a = crop(np.asarray(img, dtype=np.float64))
    return [np.percentile(a, p) for p in (2, 10, 50, 90, 98)]
slider = sys.argv[1]
PHOTO = os.environ.get("PHOTO", "huntsp")
info = PHOTOS[PHOTO]
lr0 = load_l(os.path.join(LR, info["zero"] + ".png"))
sl0 = load_l(os.path.join(SL, PHOTO, slider, f"{slider}_+000.png"))
print(f"{PHOTO} {slider}: local-contrast ratio v/zero at blur sigma 2, 8, 32 px, then luma p2 p10 p50 p90 p98 change")
for v, stem in sorted(info[slider].items()):
    if not os.path.exists(os.path.join(SL, PHOTO, slider, f"{slider}_{v:+04d}.png")):
        continue  # a value Storylight was not rendered at (only the +-100 ends are, for #543's ends)
    lr = load_l(os.path.join(LR, stem + ".png")); sl = load_l(os.path.join(SL, PHOTO, slider, f"{slider}_{v:+04d}.png"))
    lrr = [hp_std(lr, s) / hp_std(lr0, s) for s in (2, 8, 32)]
    slr = [hp_std(sl, s) / hp_std(sl0, s) for s in (2, 8, 32)]
    lp = np.array(pct(lr)) - np.array(pct(lr0)); sp = np.array(pct(sl)) - np.array(pct(sl0))
    print(f"-- {slider} {v:+d}")
    print("   local contrast ratio  LR " + " ".join(f"{x:.3f}" for x in lrr) + "   SL " + " ".join(f"{x:.3f}" for x in slr))
    print("   luma change           LR " + " ".join(f"{x:+6.1f}" for x in lp) + "   SL " + " ".join(f"{x:+6.1f}" for x in sp))
