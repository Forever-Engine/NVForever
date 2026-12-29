"""The plans of the casino Luck measurement (docs/spec-notes/casino-luck.md §2).

Usage: python plans.py OUTDIR     (writes every plan as OUTDIR/NAME.json)

  full1, full3    the two halves of the main run, iFPSClamp=3 (about 28 times normal pace)
  full2, full4    speed check at normal pace (iFPSClamp=0): slots and blackjack at Luck 5
  full5           speed check for roulette, iFPSClamp=20, Luck 5
  eb1             Luck 8 and 10, without and with the Early Bird trait, iFPSClamp=3
  repeat          the small run for someone else to repeat: Luck 1, 5 and 10, iFPSClamp=3
  crashes         the same for the crashes: blackjack in blocks of 40 hands, iFPSClamp=3

The order of a plan is fixed by its seed: a cell's k-th block of n is placed at (k + a random
number) / n and the blocks are sorted by that, so every cell is spread evenly over the run.
"""
import json
import random
import sys
from pathlib import Path

PLAY = {"slots": "spin", "blackjack": "double", "roulette": "spin"}


def cell(game, luck, blocks, rounds=40, policy=None, every=1, seconds=240, **more):
    return dict(game=game, luck=luck, policy=policy or PLAY[game], every=every, rounds=rounds, seconds=seconds, speed=1, **more), blocks


def plan(name, cells, rng):
    spots = [((k + rng.random()) / n, i) for i, (_, n) in enumerate(cells) for k in range(n)]
    return {"name": "luck_" + name, "log_clicks": False, "cell": "TOPSCasino", "cells": [c for c, _ in cells], "order": [i for _, i in sorted(spots)]}


def half():
    """1,000 rounds a level at slots and blackjack, roulette mostly at Luck 1, 5 and 10, and Luck 5 with 18 traits and perks."""
    cells = [cell(g, l, 25) for g in ("slots", "blackjack") for l in range(1, 11)]
    cells += [cell("blackjack", l, n, policy="stay") for l, n in ((1, 13), (5, 12), (10, 13))]
    cells += [cell(g, 5, 25, extra="traits") for g in ("slots", "blackjack")]
    spins = {1: 14, 10: 14, 5: 6, **{l: 3 for l in (2, 3, 4, 6, 7, 8, 9)}}
    cells += [cell("roulette", l, n, 250, every=2) for l, n in sorted(spins.items())]
    return cells + [cell("roulette", 5, 5, 250, every=2, extra="traits")]


def slow():
    return [cell(g, 5, 10, 15, every=3) for g in ("slots", "blackjack")]


def early_bird():
    arms = [(10, "none"), (10, "earlybird"), (8, "none"), (8, "earlybird")]
    return [(dict(game=g, luck=l, extra=e, policy=PLAY[g], every=1, rounds=r, seconds=240, speed=1), n) for g, n, r in (("slots", 50, 40), ("blackjack", 112, 18)) for l, e in arms]


def plans():
    rng = random.Random(6600)
    out = [plan("full1", half(), rng), plan("full2", slow(), rng), plan("full3", half(), rng), plan("full4", slow(), rng),
           plan("full5", [cell("roulette", 5, 16, 125, every=2, seconds=400)], rng)]
    rng = random.Random(12767)
    # A short trial came first and drew from the same numbers.
    trial = [(c, 2) for c, _ in early_bird()]
    plan("trial", trial, rng)
    out.append(plan("eb1", early_bird(), rng))
    rng = random.Random(10495)
    # 18 hands a block: the crashes of the main run all came later in a block (README.md).
    out.append(plan("repeat", [cell("slots", l, 25) for l in (1, 5, 10)] + [cell("blackjack", l, 56, 18) for l in (1, 5, 10)], rng))
    out.append(plan("crashes", [cell("blackjack", l, 15) for l in (1, 5, 10)], rng))
    return {p["name"][5:]: p for p in out}


if __name__ == "__main__":
    Path(sys.argv[1]).mkdir(parents=True, exist_ok=True)
    for name, p in plans().items():
        (Path(sys.argv[1]) / f"{name}.json").write_text(json.dumps(p, indent=1), encoding="utf-8")
        print(name, len(p["order"]), "blocks,", sum(p["cells"][i]["rounds"] for i in p["order"]), "rounds")
