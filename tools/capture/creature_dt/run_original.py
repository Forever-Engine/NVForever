"""Play the creature armor runs in a copy of the original game (Windows).

Usage: python run_original.py COPY [JOB ...] [--jip-defaults] [--prepare]

COPY is a folder made as tools/capture/casino_luck/README.md says (steps 1 to 3): xNVSE and JIP LN, no other plugin.
JOB: full (default), extra, guns, worn, wear, short. Each is one start of the game, which closes by itself.
Every JIP LN game patch is switched off, unless --jip-defaults is given. --prepare writes the files and starts nothing.
The logs are COPY\\creaturedt-JOB.log. Nothing outside COPY is written.
"""
import importlib.util
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent


def load(name, path):
    """A module by its file: casino_luck has a make_scripts.py too."""
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


# casino_luck's runner finds its own modules first, if this folder isn't in front of it.
sys.path[:] = [p for p in sys.path if Path(p or ".").resolve() != HERE]
run_repeat = load("casino_run_repeat", HERE.parent / "casino_luck/run_repeat.py")
make_scripts = load("creature_dt_make_scripts", HERE / "make_scripts.py")

JOBS = ("full", "extra", "guns", "worn", "wear", "short")
SETTINGS = {"General": {**run_repeat.SETTINGS["General"], "iFPSClamp": "0"}, "Display": run_repeat.SETTINGS["Display"]}


def prepare(game, job, jip_defaults):
    default, kept = game / "Fallout_default.ini", game / "Fallout_default.ini.before-creature-dt"
    if not kept.exists():
        kept.write_bytes(default.read_bytes())
    text = run_repeat.with_settings(kept.read_text("cp1252"), SETTINGS)
    for name in ("Fallout_default.ini", "Fallout.ini", "FalloutPrefs.ini"):
        (game / name).write_bytes(text.encode("cp1252"))
    for old in (game / "Data/NVSE/user_defined_functions").glob("lk_*.gek"):
        old.unlink()
    make_scripts.main(game, job)
    ini = game / "Data/NVSE/Plugins/jip_nvse.ini"
    if jip_defaults:
        ini.unlink(missing_ok=True)
    else:
        ini.write_bytes((HERE / "jip-all-off.ini").read_bytes())


def play(game, job):
    log = game / "creaturedt.log"
    log.unlink(missing_ok=True)
    print(f"{job}: starting", flush=True)
    subprocess.Popen([str(game / "nvse_loader.exe")], cwd=game)
    for _ in range(60):
        if run_repeat.running():
            break
        time.sleep(1)
    else:
        sys.exit("The game did not start. Is Steam running?")
    while run_repeat.running():
        time.sleep(2)
    if not log.exists() or "DONE|" not in log.read_text("latin-1"):
        sys.exit(f"{job}: the run did not finish. nvse.log and creaturedt.log say how far it came.")
    log.replace(game / f"creaturedt-{job}.log")
    print(f"{job}: done", flush=True)


def main(args):
    names = [a for a in args if not a.startswith("--")]
    if not names or set(names[1:]) - set(JOBS):
        sys.exit(__doc__)
    game, jobs = Path(names[0]), names[1:] or ["full"]
    wrong = run_repeat.problems(game)
    if wrong:
        sys.exit("Not started:\n- " + "\n- ".join(wrong))
    if "--prepare" not in args and run_repeat.running():
        sys.exit("Fallout: New Vegas is running already. Close it first.")
    for job in jobs:
        prepare(game, job, "--jip-defaults" in args)
        if "--prepare" not in args:
            play(game, job)


if __name__ == "__main__":
    main(sys.argv[1:])
