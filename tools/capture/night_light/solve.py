"""Find where the original's night light comes from, hour by hour (README.md).

    python tools/capture/night_light/solve.py ORIGINAL OURS

ORIGINAL holds the pictures of the `directions` job as `n<hour>_<heading>_s0.png` and `_s2.png`
(the Sunlight Dimmer at 0 and at 2.2: the difference is what the night light gives). OURS holds
NVForever's pictures of the same views at 21:00 as `<heading>_<side>.png`: the light taken away
(`0`) and coming from the E, N, W, S, U(p) and D(own), at the dimmer's 2.2.

The six give how each surface faces. The direction printed is the mean of those whose light
matches the original's within 0.01 of the best correlation over the four headings; the strength
is relative to the share the light had in OURS.

Needs Python 3.10, numpy and Pillow.
"""
import argparse
import math
from pathlib import Path

import numpy as np
from PIL import Image

HOURS = "20_5 21 22 23 0_2 1 2 3 4 5 5_6".split()
HEADINGS = "44 224 134 314".split()
BLOCK = 10


def grey(path):
    return np.asarray(Image.open(path).convert("RGB").resize((1280, 720))).astype(float).mean(2)


def blocks(a):
    """Means of 10x10 blocks, without the sky above and the edges."""
    return a.reshape(72, BLOCK, 128, BLOCK).mean((1, 3))[20:62, 8:120]


def facing(folder, heading):
    dark = grey(folder / f"{heading}_0.png")
    g = {k: blocks(grey(folder / f"{heading}_{k}.png") - dark) for k in "ENWSUD"}
    return np.stack([g["E"] - g["W"], g["N"] - g["S"], g["U"] - g["D"]])


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("original", type=Path)
    p.add_argument("ours", type=Path)
    args = p.parse_args()
    normals = {h: facing(args.ours, h) for h in HEADINGS}
    az, el = np.radians(np.arange(0, 360, 5)), np.radians(np.arange(2, 90, 4))
    tried = np.array([(math.cos(e) * math.sin(a), math.cos(e) * math.cos(a), math.sin(e)) for a in az for e in el])
    print("hour   azimuth elevation correlation strength")
    for hour in HOURS:
        xs, ys = [], []
        for heading, n in normals.items():
            shot = [grey(args.original / f"n{hour}_{heading}_{s}.png") for s in ("s2", "s0")]
            o = blocks(shot[0] - shot[1])
            keep = (np.abs(n).sum(0) > 8) & (o < 110) & (o > -5)
            xs.append(n[:, keep])
            ys.append(o[keep])
        n, y = np.concatenate(xs, 1), np.concatenate(ys)
        lit = np.maximum(0, tried @ n)
        c = np.array([np.corrcoef(row, y)[0, 1] for row in lit])
        best = int(np.argmax(c))
        m = tried[c > c.max() - 0.01].mean(0)
        azimuth = math.degrees(math.atan2(m[0], m[1])) % 360
        elevation = math.degrees(math.asin(m[2] / np.linalg.norm(m)))
        strength = (lit[best] @ y) / (lit[best] @ lit[best])
        print(f"{hour:5} {azimuth:8.0f} {elevation:9.0f} {c[best]:11.2f} {strength:8.2f}")


if __name__ == "__main__":
    main()
