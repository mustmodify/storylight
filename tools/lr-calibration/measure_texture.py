"""Texture at a matching scale (todo #799): Lightroom's full-size Texture exports against Storylight rendered at the same width.

Texture is a FINE-radius effect. At the 1024 px the other sliders were calibrated at, Lightroom's full-size Texture has been downsampled away
while Storylight's is drawn at its 1024 px source, so that comparison measured the scale, not the slider (#543 ends). Here both sides are at one
width W: Storylight from slider_strips run with STORYLIGHT_STRIP_WIDTH = STORYLIGHT_STRIP_SHOWN = W (the strips' source is the half-resolution
demosaic, so W is at most 4096 for an R5, which is also the app's working width), Lightroom's 8192 px export shrunk to W with a box filter.
The same is done at several W, so how the two sliders' effect changes with scale can be seen. The measure is the one measure_local.py uses: the
std of (luma - Gaussian blur of luma) at blur sigma 1, 2 and 4 px, as a ratio to the zero render, over a central crop (default 1024 x 1024 so it
skips the vignette and fits in memory).

Usage (PHOTO is bird or huntsp; SLDIR holds <W>/PHOTO/texture/texture_+100.png, texture_+000.png and texture_-100.png for each W in WIDTHS):
  set PHOTO=bird && set SLDIR=C:\\...\\texture-scales\\before && set WIDTHS=4096,2048,1024 && python measure_texture.py
"""
import os
import sys

import numpy as np
from PIL import Image, ImageFilter

Image.MAX_IMAGE_PIXELS = None
LR_DIR = os.path.join(os.path.join(os.path.expanduser("~"), "storylight-wt", "_pictures"), "lr-export")
# the Lightroom export of each value and the zero of the same raw (found by the embedded settings, #543 ends)
PHOTOS = {
    "bird": dict(zero="_T1A4849-2-40", texture={100: "_T1A4849-2-54", -100: "_T1A4849-2-55"}),
    "huntsp": dict(zero="_T1A4597-2", texture={100: "_T1A4597-2-43", -100: "_T1A4597-2-44"}),
}
CROP = int(os.environ.get("CROP", "1024"))
SIGMAS = (1, 2, 4)


def luma_crop(path, width=None):
    im = Image.open(path).convert("L")
    if width and im.size[0] != width:
        im = im.resize((width, round(im.size[1] * width / im.size[0])), Image.BOX)
    w, h = im.size
    c = min(CROP, w, h)
    x0, y0 = (w - c) // 2, (h - c) // 2
    return im.crop((x0, y0, x0 + c, y0 + c)), (w, h)


def hp_std(img, sigma):
    b = np.asarray(img.filter(ImageFilter.GaussianBlur(sigma)), dtype=np.float64)
    a = np.asarray(img, dtype=np.float64)
    m = int(sigma * 4) + 1  # leave out the blur's own border
    return (a - b)[m:-m, m:-m].std()


def main():
    photo = os.environ.get("PHOTO", "bird")
    sldir = os.environ.get("SLDIR")
    if not sldir:
        sys.exit("set SLDIR to the folder with <W>/PHOTO/texture/texture_+100.png")
    info = PHOTOS[photo]
    for width in [int(x) for x in os.environ.get("WIDTHS", "4096,2048,1024").split(",")]:
        lr0, lr_size = luma_crop(os.path.join(LR_DIR, info["zero"] + ".jpg"), width)
        sl0, sl_size = luma_crop(os.path.join(sldir, str(width), photo, "texture", "texture_+000.png"))
        print()
        print(f"{photo} at {width} px wide: Lightroom {lr_size[0]}x{lr_size[1]} (shrunk from its export), Storylight {sl_size[0]}x{sl_size[1]}, centre crop {CROP} px")
        lr_zero = [hp_std(lr0, s) for s in SIGMAS]
        sl_zero = [hp_std(sl0, s) for s in SIGMAS]
        print("local-contrast ratio (value / zero) at blur sigma " + ", ".join(f"{s} px" for s in SIGMAS))
        for v, stem in sorted(info["texture"].items()):
            lr, _ = luma_crop(os.path.join(LR_DIR, stem + ".jpg"), width)
            sl, _ = luma_crop(os.path.join(sldir, str(width), photo, "texture", f"texture_{v:+04d}.png"))
            lrr = [hp_std(lr, s) / lr_zero[i] for i, s in enumerate(SIGMAS)]
            slr = [hp_std(sl, s) / sl_zero[i] for i, s in enumerate(SIGMAS)]
            print(f"-- texture {v:+d}")
            print("   Lightroom  " + " ".join(f"{x:.3f}" for x in lrr))
            print("   Storylight " + " ".join(f"{x:.3f}" for x in slr))
            print("   SL/LR of the EFFECT (ratio - 1) " + " ".join(f"{(a - 1) / (b - 1):.2f}" if abs(b - 1) > 1e-3 else "n/a" for a, b in zip(slr, lrr)))


if __name__ == "__main__":
    main()
