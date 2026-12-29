"""Per gun: did a shot move the aim, and how far did the picture turn. Usage: python analyze.py LOG [LOG ...]

Reads the logs of make_scripts.py (what a log holds is in its first comment). Standard library only.
Aim: how far the player's pitch and heading moved over the frames from before the first shot to the rest
after the last. Nod: how far the camera turned up, down and aside, from where the point ahead is drawn,
until a reload plays (animation action 9 or 17). Reload: the same from then on. A turn of a degrees moves the point by f * tan(a), and f comes from the script's own turn of 1
degree up at the end of the case, or from the first case fired from the hip if a reload spoiled that turn.
"-": not read (third person, the idle camera, or no reload).
"""
import math
import sys
from collections import defaultdict
from pathlib import Path

RELOADS = (9, 17)
COLUMNS = "gun|view|aimed|shots|pitch moved|heading moved|1 degree is|nod up|nod down|nod aside|reload up|reload down|shooter moved, units"


def read(path):
    """The cases of a log in order: {"case": fields, "rows": frames, "shots": n, "place": positions}."""
    cases, last = {}, defaultdict(list)
    for line in Path(path).read_text("latin-1").splitlines():
        f = line.strip().split("|")
        if f[0] == "CASE":
            cases[int(f[3])] = {"case": f, "rows": [], "shots": 0, "calls": 0, "place": []}
        elif f[0] == "T" and int(f[3]) in cases:
            last = cases[int(f[3])]
            last["rows"].append([float(x) for x in f[1:]])
        elif f[0] == "P" and cases:
            last["place"].append((int(f[1]), [float(x) for x in f[6:9]]))
        elif f[0] == "SHOT" and int(f[3]) in cases:
            cases[int(f[3])]["shots"] += 1
        elif f[0] == "CALL" and int(f[3]) in cases:
            cases[int(f[3])]["calls"] += 1
    return [cases[k] for k in sorted(cases)]


def span(values):
    return max(values) - min(values) if values else float("nan")


def scale(rows):
    """f in picture heights, from the script's own turn against the first frame; None if a reload spoiled it."""
    after = [r for r in rows if r[3] == 71]
    if not after or any(r[11] in RELOADS for r in after):
        return None
    turn = math.radians(rows[0][5] - after[-1][5])
    f = (after[-1][8] - rows[0][8]) / math.tan(turn) if turn > 1e-3 else 0
    return f if f > 0 else None


def turns(rows, f, base):
    """Up, down and aside, degrees, of the frames against the point's first place."""
    up = [math.degrees(math.atan((r[8] - base[8]) / f)) for r in rows]
    aside = [abs(math.degrees(math.atan((r[7] - base[7]) * 16 / 9 / f))) for r in rows]
    return max(up), -min(up), max(aside)


def report(path):
    cases = read(path)
    scales = [scale(c["rows"]) for c in cases]
    hip = next((f for c, f in zip(cases, scales) if f and c["case"][6] == "0"), None)
    out, shots = [f"== {Path(path).name}", COLUMNS], 0
    for c, own in zip(cases, scales):
        head, rows = c["case"], c["rows"]
        f = own or (hip if head[6] == "0" else None)
        fired = [r for r in rows if r[3] in (4, 5, 6, 61)]
        n = c["shots"] or c["calls"]
        shots += n
        text = ["-"] * 5
        # The point stays near the middle while the camera only nods; the idle camera takes it anywhere.
        near = f and all(abs(r[7] - 0.5) < 0.1 for r in fired)
        if near and head[5] == "1":
            first = next((i for i, r in enumerate(fired) if r[11] in RELOADS), len(fired))
            text = [f"{round(x, 2) + 0:.2f}" for x in turns(fired[:first], f, fired[0])]
            if fired[first:]:
                text += [f"{round(x, 2) + 0:.2f}" for x in turns(fired[first:], f, fired[0])[:2]]
            else:
                text += ["-", "-"]
        frames = {int(r[0]) for r in fired}
        place = [p for k, p in c["place"] if k in frames]
        moved = f"{max(span([p[i] for p in place]) for i in range(3)):.1f}" if place else "-"
        out.append("|".join([head[4], head[5], head[6], str(n), f"{span([r[5] for r in fired]):.5f}", f"{span([r[6] for r in fired]):.5f}",
                             f"{f * math.tan(math.radians(1)):.5f}" if near else "-", *text, moved]))
    out.append(f"shots: {shots}")
    return out


if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    for p in sys.argv[1:]:
        print("\n".join(report(p)))
