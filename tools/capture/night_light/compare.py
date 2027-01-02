"""How far NVForever's pictures of a place are from the original's (README.md).

    python tools/capture/night_light/compare.py FOLDER BUILD [BUILD ...]

FOLDER holds `<view>.png` from the original and `<view>-<build>.png` from NVForever, taken from
the same eye at the same hour and weather. Printed per view, in display values of 255: the median
colour of each picture, its 99th percentile of brightness (the lamps), and for the builds the mean
difference over 20-pixel blocks (lower is closer) and the mean brightness minus the original's.
Then each lamp of LAMPS up close: the mean colour of the brightest 5 % of its box.

Needs Python 3.10, numpy and Pillow.
"""
import argparse
from pathlib import Path

import numpy as np
from PIL import Image

BLOCK = 20
# (left, top, right, bottom) of 1280 x 720, by the first word of the view's name
LAMPS = {
    "saloon": {"window": (160, 350, 265, 560), "OPEN sign": (400, 290, 610, 410)},
    "strip": {"the Tops' windows": (245, 200, 580, 420)},
    "sign": {"Vault 21 sign": (0, 0, 1280, 720)},
}


def load(path):
    return np.asarray(Image.open(path).convert("RGB").resize((1280, 720))).astype(float)


def blocks(a):
    return a.reshape(720 // BLOCK, BLOCK, 1280 // BLOCK, BLOCK, 3).mean((1, 3))


def brightest(a, box):
    x0, y0, x1, y1 = box
    a = a[y0:y1, x0:x1].reshape(-1, 3)
    level = a.mean(1)
    return "(%3.0f,%3.0f,%3.0f)" % tuple(a[level >= np.percentile(level, 95)].mean(0))


def line(name, a, original=None):
    median = "(%3.0f,%3.0f,%3.0f)" % tuple(np.median(a, (0, 1)))
    text = f"{name:24} median {median}  p99 {np.percentile(a.mean(2), 99):5.0f}"
    if original is not None:
        text += f"  difference {np.abs(blocks(a) - blocks(original)).mean():5.1f}  brighter by {a.mean() - original.mean():+5.1f}"
    return text


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("folder", type=Path)
    p.add_argument("builds", nargs="+")
    args = p.parse_args()
    for path in sorted(args.folder.glob("*.png")):
        if "-" in path.stem:
            continue
        original = load(path)
        print(line(path.stem, original))
        for b in args.builds:
            ours = args.folder / f"{path.stem}-{b}.png"
            if ours.exists():
                print(line(f"  {b}", load(ours), original))
        for lamp, box in LAMPS.get(path.stem.split("_")[0], {}).items():
            found = [("original", path)] + [(b, args.folder / f"{path.stem}-{b}.png") for b in args.builds]
            print(f"  {lamp}: " + "  ".join(f"{n} {brightest(load(f), box)}" for n, f in found if f.exists()))


if __name__ == "__main__":
    main()
