"""Write the capture jobs of the night light and the lamps' Emissive Mult (README.md).

    python tools/capture/night_light/jobs.py OUT

Writes one `<name>.steps.json` per job into OUT, for `tools/capture/capture_run.py` with a save
outdoors by the Prospector Saloon (x -67700, y 3000). `directions` and `lamps` change one image
space value at a time through JIP LN's SetImageSpaceTrait; nothing is written to a plugin.
"""
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import capture_frames as cf  # noqa: E402
import capture_steps as cs  # noqa: E402

CLEAR = "000FFC88"  # NVWastelandClear
IMAGE_SPACE = 0x0008809D  # NVDefaultExterior, the worldspaces' image space
EMISSIVE_MULT, SUNLIGHT_DIMMER = 3, 11  # SetImageSpaceTrait's numbers
HOURS = ("20.5", "21", "22", "23", "0.2", "1", "2", "3", "4", "5", "5.6")
HEADINGS = ("44.75", "134.75", "224.75", "314.75")
EYE = 118  # of the eye over the feet

# name: travel command, eye (z None: standing on the ground), pitch, heading, field of view, weather
SALOON = ("cow WastelandNV -17 0", (-67700, 3000, None), -12, 44.75, 75, CLEAR)
PRIMM_EAST = ("cow WastelandNV -14 -13", (-53600, -51296, 6000), 4, 90, 75, CLEAR)
PRIMM_NORTH = ("cow WastelandNV -14 -13", (-53600, -51296, 6000), 4, 0, 75, CLEAR)
STRIP = ("cow TheStripWorldNew 0 0", (-600, -7000, 1419), -10, 343, 75, None)
SIGN = ("cow TheStripWorldNew 0 0", (-600, -7000, 1419), -12, 345, 25, None)
GOMORRAH = ("cow GamorrahWorld 0 0", (5180, 2800, 2200), -15, 180, 75, None)
VAULT_3 = ("coc Vault3b", (-1015, 3500, 6297), -10, 0, 75, None)
VAULT_19 = ("coc Vault19a", (-2080, 3330, 2466), -10, 0, 75, None)
HOOVER = ("coc HooverDamIntPowerPlant01", (3736, 4200, 11790), -25, 0, 75, None)

# The clock is stepped to an hour: a low TimeScale while it moves crashes the game.
TO_NOON, TO_DUSK, TO_NIGHT, TO_DAWN = (18, 14, 12), (14, 16, 18, 19, 19.83), (15, 17, 19, 20, 21), (21, 23, 1, 3, 5)


def console(text):
    return {"console": text}


def frames(n):
    return {"frames": n}


def trait(number, value):
    lines = ['let fM := GetModIndex "FalloutNV.esm"', f"let rI := BuildRef fM {IMAGE_SPACE}",
             f"SetImageSpaceTrait rI {number} {value}"]
    return {"script": cs.function(["float fM", "ref rI"], lines, returns_value=False)}


def look(heading, pitch):
    return cf.script(f"player.SetAngle Z {heading}", f"player.SetAngle X {pitch}")


def picture(name):
    return {"screenshot": name.replace(".", "_")}


def start():
    return [frames(150), console("tgm"), cf.script(cf.FIRST_PERSON), console("tm"), console("fov 75"), frames(20)]


def hours(steps):
    return [s for h in steps for s in (console(f"set gamehour to {h}"), frames(20))]


def go(view, hour):
    travel, (x, y, z), pitch, heading, fov, weather = view
    steps = [console(travel), frames(240), console("CloseAllMenus"), cf.script(cf.FIRST_PERSON),
             console(f"set gamehour to {hour}"), console(f"fov {fov}")]
    if weather:
        steps.append(console(f"fw {weather}"))
    if z is not None:
        steps.append(console("tcl"))
    height = 8600 if z is None else z - EYE
    steps += [console(f"player.setpos x {x}"), console(f"player.setpos y {y}"), console(f"player.setpos z {height}")]
    return steps + [look(heading, pitch), frames(220)]


def leave(view):
    return [] if view[1][2] is None else [console("tcl")]


def directions():
    """Four headings at eleven hours of one night, the Sunlight Dimmer at 0 and at 2.2."""
    steps = start() + [console(f"fw {CLEAR}")] + hours((13, 11, 13, 17, 19, 20))
    for h in HOURS:
        steps += [console(f"set gamehour to {h}"), frames(30)]
        for az in HEADINGS:
            steps.append(look(az, -4))
            for tag, value in (("s0", 0), ("s2", 2.2)):
                steps += [trait(SUNLIGHT_DIMMER, value), frames(16), picture(f"n{h}_{int(float(az))}_{tag}")]
        steps.append(cf.num("GameHour", h, "hour"))
    return steps


def sweep(view, hour_steps, name, values):
    """One view with the image space's Emissive Mult at each of `values`."""
    steps = start() + hours(hour_steps) + go(view, hour_steps[-1]) + [picture(name)]
    for v in values:
        steps += [trait(EMISSIVE_MULT, v), frames(150), picture(f"{name}_em{v}")]
    return steps + leave(view)


def places(rounds):
    steps = start()
    for hour_steps, views in rounds:
        steps += hours(hour_steps)
        for name, view in views:
            steps += go(view, hour_steps[-1]) + [picture(f"{name}{hour_steps[-1]}"), cf.num("GameHour", name, "hour")]
            steps += leave(view)
    return steps


JOBS = {
    "directions": lambda: directions(),
    "lamps": lambda: sweep(SALOON, TO_NIGHT, "saloon", (0, 0.5, 0.75, 2.25, 3)),
    "sign": lambda: sweep(SIGN, TO_NIGHT, "sign", (0, 0.75, 1.5, 2.5)),
    "night": lambda: places([(TO_NIGHT, [("saloon", SALOON), ("primm_east", PRIMM_EAST), ("primm_north", PRIMM_NORTH),
                                         ("strip", STRIP), ("gomorrah", GOMORRAH)])]),
    "indoors": lambda: places([(TO_NOON, [("vault3", VAULT_3), ("vault19", VAULT_19), ("hoover", HOOVER)])]),
    "day": lambda: places([(TO_NOON, [("saloon", SALOON), ("primm_east", PRIMM_EAST), ("strip", STRIP), ("sign", SIGN)]),
                           (TO_DUSK, [("saloon", SALOON), ("strip", STRIP), ("sign", SIGN), ("primm_east", PRIMM_EAST)]),
                           (TO_DAWN, [("saloon", SALOON), ("primm_east", PRIMM_EAST), ("strip", STRIP)])]),
}


def job(name):
    return {"format": "fnv.capture.steps/1", "name": f"night_light_{name}", "title": f"Night light and lamps: {name} (#10920)",
            "start": "a save outdoors by the Prospector Saloon", "steps": JOBS[name]()}


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    out = Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    for n in JOBS:
        path = out / f"night_light_{n}.steps.json"
        path.write_text(json.dumps(job(n), indent=1) + "\n", encoding="utf-8")
        print(path, len(JOBS[n]()), "steps")
