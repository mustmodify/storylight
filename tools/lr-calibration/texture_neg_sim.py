"""Texture's NEGATIVE side on the CPU (todo #799): which (blur level, gain) makes -100 smooth like Lightroom's?

The shader multiplies the pixel by pow(r, amount * gain), r = (luma + 0.003) / (blur luma + 0.003), the blur read from the mip chain at a level.
At -100 and gain 2 that is blur^2 / pixel: it inverts the detail around the blur instead of smoothing it (gain 1 would be the blur itself). This
simulates the same arithmetic on the linear source slider_strips dumps (STORYLIGHT_STRIP_DUMP), shows the displayed luma as the linear luma to the
power 1/2.2, and prints the local-contrast ratio value/zero at blur sigma 1, 2, 4 (measure_texture.py's measure) for a grid of levels and gains,
next to Lightroom's -100 numbers. The tone curve and the default look are left out, so use it to choose candidates, then render the real shader.

  python texture_neg_sim.py <dump dir holding bird.bin and huntsp.bin>
"""
import os
import struct
import sys

import numpy as np
from PIL import Image, ImageFilter

LR = {"bird": (0.878, 0.884, 0.891), "huntsp": (0.707, 0.724, 0.749)}  # measure_texture.py, Lightroom -100, sigma 1 2 4
CROP = 1024
SIGMAS = (1, 2, 4)


def load(path):
    with open(path, "rb") as f:
        w, h = struct.unpack("<II", f.read(8))
        a = np.frombuffer(f.read(w * h * 12), dtype="<f4").reshape(h, w, 3)
    return a


def luma(a):
    return 0.2126 * a[..., 0] + 0.7152 * a[..., 1] + 0.0722 * a[..., 2]


def blur_at(y, level):
    """The luma read from a mip chain at a (fractional) level: a box mip, bilinear, lerped between the two nearest levels."""
    def at(l):
        if l == 0:
            return y
        k = 2 ** l
        h, w = y.shape
        hh, ww = h // k * k, w // k * k
        small = y[:hh, :ww].reshape(hh // k, k, ww // k, k).mean(axis=(1, 3))
        im = Image.fromarray(small.astype(np.float32), mode="F").resize((w, h), Image.BILINEAR)
        return np.asarray(im)
    lo = int(np.floor(level))
    t = level - lo
    return at(lo) if t < 1e-6 else (1 - t) * at(lo) + t * at(lo + 1)


def gauss(a, sigma):
    """A separable Gaussian blur of a float image (PIL cannot filter float images)."""
    r = int(sigma * 4) + 1
    k = np.exp(-0.5 * (np.arange(-r, r + 1) / sigma) ** 2)
    k /= k.sum()
    pad = np.pad(a, r, mode="edge")
    tmp = np.zeros((pad.shape[0], a.shape[1]))
    for i, w in enumerate(k):
        tmp += w * pad[:, i:i + a.shape[1]]
    out = np.zeros(a.shape)
    for i, w in enumerate(k):
        out += w * tmp[i:i + a.shape[0], :]
    return out


def hp_std(a, sigma):
    b = gauss(a, sigma)
    m = int(sigma * 4) + 1
    return (a - b)[m:-m, m:-m].std()


def crop(a):
    h, w = a.shape
    y0, x0 = (h - CROP) // 2, (w - CROP) // 2
    return a[y0:y0 + CROP, x0:x0 + CROP]


def main():
    d = sys.argv[1]
    for photo in ("bird", "huntsp"):
        y = luma(load(os.path.join(d, photo + ".bin"))).astype(np.float64)
        disp = lambda lin: np.clip(lin, 0, None) ** (1 / 2.2)
        zero = [hp_std(crop(disp(y)), s) for s in SIGMAS]  # (crop first: the blur is slow in numpy)
        print(f"\n{photo}: Lightroom -100 {LR[photo]}")
        for level in (0.0, 1.0, 2.0, 3.0):
            b = blur_at(y, level)
            r = np.clip((y + 0.003) / (b + 0.003), 0.2, 5.0)
            for gain in (2.0, 1.0, 0.5, 0.35, 0.25, 0.15):
                out = y * r ** (-gain)
                v = [hp_std(crop(disp(out)), s) / zero[i] for i, s in enumerate(SIGMAS)]
                print(f"  level {level:.0f} gain {gain:4.2f}: " + " ".join(f"{x:.3f}" for x in v))


if __name__ == "__main__":
    main()
