"""Which Lightroom export holds which single-slider value (read from each file's embedded crs settings).

The raws are named by file only; STORYLIGHT_CALIBRATION_RAWS names the folder that holds them (see raw_path)."""
import os

def raw_path(photo):
    """Where a photo's raw is, from the folder in STORYLIGHT_CALIBRATION_RAWS."""
    folder = os.environ.get("STORYLIGHT_CALIBRATION_RAWS")
    if not folder:
        raise SystemExit("set STORYLIGHT_CALIBRATION_RAWS to the folder of the calibration raws")
    return os.path.join(folder, PHOTOS[photo]["raw"])

def n(stem, k):
    return f"{stem}-{k}"

P3 = "_T1A3847"
B4 = "_T1A4849-2"
H4 = "_T1A4597-2"

PHOTOS = {
    "prom": dict(
        raw="_T1A3847.CR3", zero=f"{P3} zeroed",
        blacks={-20: f"{P3} black -20 ", -60: f"{P3} black -60", 40: f"{P3} black plus 40"},
        whites={-20: f"{P3} white down 20", -60: f"{P3} white down 60", 40: f"{P3} white up 40"},
        highlights={-20: f"{P3} highlights down 20", -60: f"{P3} highlights down 60", 40: f"{P3} highlights up 40"},
        shadows={-20: f"{P3} shadows down 20", -60: f"{P3} shadows down 60", 40: f"{P3} shadows up 40"},
        contrast={-20: n(P3, 6), -60: n(P3, 7), 40: n(P3, 8), 80: n(P3, 9)},
        exposure={-50: P3, -150: n(P3, 2), -250: n(P3, 3), 50: n(P3, 4), 150: n(P3, 5)},
    ),
    "bird": dict(
        raw="_T1A4849-2.CR3", zero=f"{B4} zeroed", zero_end=n(B4, 40),
        blacks={-20: B4, -60: n(B4, 2), 40: n(B4, 3), 80: n(B4, 4), 100: n(B4, 52), -100: n(B4, 53)},
        whites={-20: n(B4, 5), -60: n(B4, 6), 40: n(B4, 7), 80: n(B4, 8), 100: n(B4, 50), -100: n(B4, 51)},
        shadows={-20: n(B4, 9), 40: n(B4, 10), 80: n(B4, 11), -40: n(B4, 12), 100: n(B4, 48), -100: n(B4, 49)},
        highlights={40: n(B4, 13), 80: n(B4, 14), -20: n(B4, 15), -80: n(B4, 16), 100: n(B4, 46), -100: n(B4, 47)},
        contrast={-20: n(B4, 17), -60: n(B4, 18), 40: n(B4, 20), 80: n(B4, 21), 100: n(B4, 44), -100: n(B4, 45)},
        vibrance={40: n(B4, 28), 80: n(B4, 29), -20: n(B4, 30), -60: n(B4, 31), 100: n(B4, 60), -100: n(B4, 61)},
        saturation={40: n(B4, 32), 80: n(B4, 33), -60: n(B4, 34), -40: n(B4, 35), -20: n(B4, 36), 100: n(B4, 62), -100: n(B4, 63)},
        exposure={-50: n(B4, 22), -150: n(B4, 23), 50: n(B4, 25), 150: n(B4, 26), 250: n(B4, 27)},
        texture={100: n(B4, 54), -100: n(B4, 55)},
        clarity={100: n(B4, 56), -100: n(B4, 57)},
        dehaze={100: n(B4, 58), -100: n(B4, 59)},
    ),
    "huntsp": dict(
        raw="_T1A4597-2.CR3", zero=H4,
        blacks={-20: n(H4, 17), -60: n(H4, 18), 40: n(H4, 19), 80: n(H4, 20), 100: n(H4, 41), -100: n(H4, 42)},
        whites={-20: n(H4, 13), -60: n(H4, 14), 40: n(H4, 15), 80: n(H4, 16), 100: n(H4, 40), -100: n(H4, 39)},
        shadows={40: n(H4, 7), 20: n(H4, 8), 80: n(H4, 9), -40: n(H4, 10), -20: n(H4, 11), -60: n(H4, 12), 100: n(H4, 38), -100: n(H4, 37)},
        highlights={20: n(H4, 2), 60: n(H4, 3), -40: n(H4, 4), -80: n(H4, 5), 100: n(H4, 34), -100: n(H4, 35)},
        vibrance={-20: n(H4, 21), -60: n(H4, 22), 40: n(H4, 23), 80: n(H4, 24), 100: n(H4, 49), -100: n(H4, 50)},
        saturation={-20: n(H4, 25), -60: n(H4, 26), 40: n(H4, 27), 80: n(H4, 28), 100: n(H4, 51), -100: n(H4, 52)},
        clarity={30: n(H4, 30), -30: n(H4, 31), 100: n(H4, 45), -100: n(H4, 46)},
        dehaze={30: n(H4, 32), -30: n(H4, 33), 100: n(H4, 47), -100: n(H4, 48)},
        texture={100: n(H4, 43), -100: n(H4, 44)},
        contrast={100: n(H4, 54), -100: n(H4, 53)},
    ),
}
