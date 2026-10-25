"""Texture's POSITIVE side on the CPU (todo #799): is the +100 effect linear in the gain, and what gain would match Lightroom's +100?

Same arithmetic as texture_neg_sim.py (the shader's pow(r, amount * gain) on the linear source, displayed as luma^(1/2.2)), at the shader's blur
level 2. Prints the local-contrast ratio value/zero at blur sigma 1, 2, 4 for a few gains next to Lightroom's +100 (measure_texture.py).

  python texture_pos_sim.py <dump dir holding bird.bin and huntsp.bin>
"""
import os
import sys

import numpy as np

import texture_neg_sim as t

LR_POS = {"bird": (1.142, 1.135, 1.127), "huntsp": (1.380, 1.338, 1.308)}


def main():
    d = sys.argv[1]
    for photo in ("bird", "huntsp"):
        y = t.luma(t.load(os.path.join(d, photo + ".bin"))).astype(np.float64)
        disp = lambda lin: np.clip(lin, 0, None) ** (1 / 2.2)
        zero = [t.hp_std(t.crop(disp(y)), s) for s in t.SIGMAS]
        b = t.blur_at(y, 2.0)
        r = np.clip((y + 0.003) / (b + 0.003), 0.2, 5.0)
        print(f"\n{photo}: Lightroom +100 {LR_POS[photo]}")
        for gain in (2.0, 1.0, 0.5, 0.35, 0.25, 0.15):
            out = y * r**gain
            v = [t.hp_std(t.crop(disp(out)), s) / zero[i] for i, s in enumerate(t.SIGMAS)]
            print(f"  +100 gain {gain:4.2f}: " + " ".join(f"{x:.3f}" for x in v))


if __name__ == "__main__":
    main()
