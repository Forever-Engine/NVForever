"""How lit signs and the glow round them compare with the original's (README.md).

    python tools/capture/night_light/halo.py FOLDER BUILD [BUILD ...]

FOLDER as for compare.py. Per sign, in display values of 255, the mean colour of its tubes (the
pixels of its box bright in the original) and of rings of pixels 1-3, 4-8, 9-16 and 17-30 steps
away from them, leaving out every pixel that is bright in any of the pictures; then for the builds
the mean difference from the original over the whole box, both blurred a little (lower is closer).

Needs Python 3.10, numpy and Pillow.
"""
import argparse
from pathlib import Path

import numpy as np
from PIL import Image, ImageFilter

BRIGHT = 235
RINGS = [(1, 3), (4, 8), (9, 16), (17, 30)]
# (left, top, right, bottom) of 1280 x 720, by the view's name
SIGNS = {
    "sign_21": {
        "Vault": (540, 10, 850, 160),
        "21": (610, 155, 790, 285),
        "casino roof edge": (820, 320, 1090, 480),
        "The Tops sign": (1000, 440, 1160, 560),
    },
    "strip_21": {
        "Vault": (628, 238, 725, 283),
        "21": (650, 278, 705, 320),
        "casino roof edge": (615, 300, 800, 370),
        "Lucky 38": (900, 0, 1200, 160),
        "gift shop neon": (560, 470, 760, 525),
    },
    "saloon_21": {"OPEN sign": (400, 290, 610, 410), "window": (150, 340, 275, 570)},
}


def steps_from(mask, most):
    """Steps of a pixel, diagonals too, from each pixel to the mask; most + 1 beyond that."""
    image = Image.fromarray((mask * 255).astype("uint8"))
    out = np.where(mask, 0, most + 1)
    for r in range(1, most + 1):
        image = image.filter(ImageFilter.MaxFilter(3))
        out[(np.asarray(image) > 0) & (out > r)] = r
    return out


def colour(a, mask):
    return "(%3.0f,%3.0f,%3.0f)" % tuple(a[mask].mean(0)) if mask.any() else "-"


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("folder", type=Path)
    p.add_argument("builds", nargs="+")
    args = p.parse_args()
    for view, signs in SIGNS.items():
        paths = [("original", args.folder / f"{view}.png")] + [(b, args.folder / f"{view}-{b}.png") for b in args.builds]
        images = [(name, Image.open(path).convert("RGB").resize((1280, 720))) for name, path in paths]
        pictures = [(name, np.asarray(i).astype(float)) for name, i in images]
        soft = {name: np.asarray(i.filter(ImageFilter.GaussianBlur(2))).astype(float) for name, i in images}
        lit = np.any([a.max(2) >= BRIGHT for _, a in pictures], 0)
        for sign, (x0, y0, x1, y1) in signs.items():
            box = np.zeros((720, 1280), bool)
            box[y0:y1, x0:x1] = True
            tubes = box & (pictures[0][1].max(2) >= BRIGHT)
            away = steps_from(tubes, RINGS[-1][1])
            print(f"{view}, {sign}")
            for name, a in pictures:
                rings = [f"{lo}-{hi} {colour(a, (away >= lo) & (away <= hi) & ~lit)}" for lo, hi in RINGS]
                text = f"  {name:9} tubes {colour(a, tubes)}  " + "  ".join(rings)
                if name != "original":
                    text += f"  difference {np.abs(soft[name][box] - soft['original'][box]).mean():5.1f}"
                print(text)


if __name__ == "__main__":
    main()
