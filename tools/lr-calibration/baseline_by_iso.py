"""#544: Storylight all-zero against Lightroom zeroed, per frame: the EV that makes Storylight's median match Lightroom's.

    python baseline_by_iso.py [box fraction, default 0.4]

Reads baseline_by_iso_frames.tsv (export file, ISO, lens-on flag, raw), and for each frame the renders
$WORK/<n>/exposure_<+-NNN>.png (hundredths of a stop) that the slider_strips test writes with
STORYLIGHT_STRIP_SLIDER=exposure and STORYLIGHT_STRIP_VALUES=-0.5,...,0.5 at STORYLIGHT_STRIP_WIDTH=1024.
WORK is the SLDIR environment variable (default: ./sl) and the exports are in LR below (edit it)."""
import glob, os, sys
import numpy as np
from PIL import Image

SP = os.path.dirname(os.path.abspath(__file__))
WORK = os.environ.get('SLDIR', os.path.join(SP, 'sl'))
LR = os.path.join(os.path.expanduser('~'), 'storylight-wt', '_pictures', 'lr-export') + os.sep
BOX = float(sys.argv[1]) if len(sys.argv) > 1 else 0.4  # central fraction of each side


def luma(a):
    return 0.2126 * a[..., 0] + 0.7152 * a[..., 1] + 0.0722 * a[..., 2]


def central(img):
    w, h = img.size
    bw, bh = int(w * BOX), int(h * BOX)
    x0, y0 = (w - bw) // 2, (h - bh) // 2
    return img.crop((x0, y0, x0 + bw, y0 + bh))


def stats(img):
    l = luma(np.asarray(central(img).convert('RGB'), dtype=np.float32))
    return np.percentile(l, [10, 50, 90]), l.mean()


rows = []
for i, line in enumerate(open(f'{SP}/baseline_by_iso_frames.tsv'), 1):
    f = line.rstrip('\n').split('\t')
    d = f'{WORK}/{i}'
    files = sorted([p for p in glob.glob(f'{d}/exposure_*.png') if 'strip' not in p])
    if not files:
        print(f'{i} {f[0]}: no render')
        continue
    lr = Image.open(LR + f[0])
    lr.draft('RGB', (2048, 2048))
    lr = lr.convert('RGB')
    sl0 = Image.open(f'{d}/exposure_+000.png')
    lr = lr.resize(sl0.size, Image.LANCZOS)
    (lp10, lp50, lp90), lmean = stats(lr)
    ev, med = [], []
    for p in files:
        v = int(os.path.basename(p)[9:-4]) / 100
        (_, m50, _), _ = stats(Image.open(p))
        ev.append(v)
        med.append(m50)
    (sp10, sp50, sp90), smean = stats(sl0)
    # the EV at which Storylight's median equals Lightroom's (medians rise with EV)
    o = np.argsort(ev); ev = [ev[k] for k in o]; med = [med[k] for k in o]
    shift = float(np.interp(lp50, med, ev)) if med[0] <= lp50 <= med[-1] else float('nan')
    rows.append((int(f[1]), f[0], f[2], sp50, lp50, lp50 - sp50, lp10 - sp10, lp90 - sp90, lmean - smean, shift))

rows.sort()
print(f'central {BOX:.0%} box; display levels (0..255); diff = Lightroom minus Storylight; shift = EV for Storylight to match the median')
print('ISO    lens  SLmed  LRmed  dMed   dP10   dP90  dMean  shiftEV  file')
for r in rows:
    print(f'{r[0]:5d}  {r[2]:>4}  {r[3]:5.1f}  {r[4]:5.1f}  {r[5]:+5.1f}  {r[6]:+5.1f}  {r[7]:+5.1f}  {r[8]:+5.1f}  {r[9]:+6.2f}   {r[1]}')
sh = np.array([r[9] for r in rows])
iso = np.array([r[0] for r in rows], dtype=float)
ok = ~np.isnan(sh)
print(f'\nshift EV: mean {sh[ok].mean():+.3f}  sd {sh[ok].std():.3f}  n {ok.sum()}')
print(f'dMed: mean {np.mean([r[5] for r in rows]):+.2f}  sd {np.std([r[5] for r in rows]):.2f}')
print(f'correlation of shift with log2(ISO): {np.corrcoef(np.log2(iso[ok]), sh[ok])[0, 1]:+.2f}')
