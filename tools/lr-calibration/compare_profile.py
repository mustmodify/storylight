"""Camera Matching / profile render vs Lightroom's export of the same photo (todo #360, #361). usage:
    python compare_profile.py <storylight png> <lightroom jpg> [label]
Both are brought to the Storylight picture's size; the central 60% is compared. Prints the luma percentiles p10/p50/p90 of
each, the mean luma difference by tone of the Lightroom picture (nine bins, 0-16 ... 224-256), and the mean CIE76 delta E
of the two (also after a 5 px blur of each, so a small misalignment does not count as colour)."""
import sys
import numpy as np
from PIL import Image, ImageFilter


def load(path, size=None, blur=0):
    im = Image.open(path).convert("RGB")
    if size and im.size != size:
        im = im.resize(size, Image.LANCZOS)
    if blur:
        im = im.filter(ImageFilter.GaussianBlur(blur))
    a = np.asarray(im, dtype=np.float64)
    h, w = a.shape[:2]
    return a[int(h * .2):int(h * .8), int(w * .2):int(w * .8)]


def luma(a):
    return 0.2126 * a[..., 0] + 0.7152 * a[..., 1] + 0.0722 * a[..., 2]


def lab(a):
    c = a / 255.0
    lin = np.where(c <= 0.04045, c / 12.92, ((c + 0.055) / 1.055) ** 2.4)
    m = np.array([[0.4124, 0.3576, 0.1805], [0.2126, 0.7152, 0.0722], [0.0193, 0.1192, 0.9505]])
    xyz = lin @ m.T / np.array([0.95047, 1.0, 1.08883])
    f = np.where(xyz > 0.008856, np.cbrt(xyz), 7.787 * xyz + 16 / 116)
    return np.stack([116 * f[..., 1] - 16, 500 * (f[..., 0] - f[..., 1]), 200 * (f[..., 1] - f[..., 2])], -1)


def main():
    sl_path, lr_path = sys.argv[1], sys.argv[2]
    label = sys.argv[3] if len(sys.argv) > 3 else ""
    size = Image.open(sl_path).size
    sl, lr = load(sl_path), load(lr_path, size)
    ls, ll = luma(sl), luma(lr)
    p = [10, 50, 90]
    print(f"{label}")
    print("  luma p10/p50/p90   SL " + " ".join(f"{np.percentile(ls, q):6.1f}" for q in p) + "   LR " + " ".join(f"{np.percentile(ll, q):6.1f}" for q in p)
          + "   SL-LR " + " ".join(f"{np.percentile(ls, q) - np.percentile(ll, q):+6.1f}" for q in p))
    bands = []
    for lo in range(0, 256, 32):
        m = (ll >= lo) & (ll < lo + 32)
        bands.append(f"{(ls[m] - ll[m]).mean():+5.1f}" if m.sum() > 200 else "   - ")
    print("  mean luma SL-LR by LR tone (0-32 ... 224-256): " + " ".join(bands))
    d = np.sqrt(((lab(sl) - lab(lr)) ** 2).sum(-1))
    sb, lb = load(sl_path, None, 5), load(lr_path, size, 5)
    db = np.sqrt(((lab(sb) - lab(lb)) ** 2).sum(-1))
    print(f"  mean dE76 {d.mean():5.2f} (blurred {db.mean():5.2f})   mean chroma SL {np.hypot(lab(sl)[..., 1], lab(sl)[..., 2]).mean():5.1f} LR {np.hypot(lab(lr)[..., 1], lab(lr)[..., 2]).mean():5.1f}")


main()
