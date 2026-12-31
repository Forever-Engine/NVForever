"""The log checks of codemod-pivot-target and codemod-draw-clock fail on a part or a clock
that does not move as it should (#10797). No game data."""
import json
import sys
import tomllib
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE))
from smoke.runner import judge  # noqa: E402
from smoke.scenarios import load  # noqa: E402

FIXTURES = HERE / "fixtures"
END = "run finished"


def pivot(turn, limit, turn_stop=(1.0, 2.0), limit_stop=(1.2, 0.4)):
    """The mod's log for the angles read in each turn."""
    out = []
    for name, angles, (at, secs) in (("turn", turn, turn_stop), ("limit", limit, limit_stop)):
        out.append(f"{name}: starts at {angles[0]:.3f}")
        out += [f"{name}: reading {i}: {b:.3f} after {a:.3f}" for i, (a, b) in enumerate(zip(angles, angles[1:]), 1)]
        out.append(f"{name}: stopped at {at:.3f} after {secs:.2f} s")
    return [f"codemod[pivot-target]: {x}" for x in [*out, "done"]] + [END]


def clock(readings, total="170 forward, 0 still, 0 back, 168 between steps, 60.0 steps a second", outside=0.0):
    out = [f"outside the motion tier: {outside:.3f}", f"first reading {readings[0]:.3f}"]
    out += [f"reading {b:.3f} after {a:.3f}" for a, b in zip(readings, readings[1:])]
    return [f"codemod[draw-clock]: {x}" for x in [*out, total]] + [END]


TURN = [i / 10 for i in range(11)]
LIMIT = [1.0, 1.1, 1.2]
CLOCK = [180.4 + 15.1 * i for i in range(12)]


class PartDrawing(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.by_name = load(HERE / "scenarios").by_name()

    def status(self, name, lines):
        return judge(self.by_name[name], lines, 0).status

    def test_a_smooth_turn_passes(self):
        self.assertEqual(self.status("codemod-pivot-target", pivot(TURN, LIMIT)), "PASS")

    def test_a_wrong_turn_fails(self):
        for why, lines in {
            "jumps to the target": pivot([0.0, 1.0], LIMIT, turn_stop=(1.0, 0.2)),
            "never moves": pivot([0.0], [0.0], (0.0, 0.0), (0.0, 0.0)),
            "goes back on the way": pivot([0.0, 0.1, 0.2, 0.3, 0.25, 0.4, 0.6, 0.8, 1.0], LIMIT),
            "stops short": pivot(TURN[:-1], LIMIT, turn_stop=(0.9, 1.8)),
            "turns at half the rate": pivot(TURN, LIMIT, turn_stop=(1.0, 4.0)),
            "passes the limit": pivot(TURN, [1.0, 2.0, 3.0], limit_stop=(3.0, 4.0)),
            "starts again from zero": pivot(TURN, [0.0, 0.6, 1.2], limit_stop=(1.2, 0.8)),
            "a call is refused": pivot(TURN, LIMIT)[:-1] + ["codemod[pivot-target]: refused: failed", END],
            "does not finish": pivot(TURN, LIMIT)[:-2] + [END],
        }.items():
            with self.subTest(why):
                self.assertEqual(self.status("codemod-pivot-target", lines), "FAIL")

    def test_a_running_clock_passes(self):
        self.assertEqual(self.status("codemod-draw-clock", clock(CLOCK)), "PASS")

    def test_a_wrong_clock_fails(self):
        for why, lines in {
            "always zero": clock([0.0] * 12, "0 forward, 170 still, 0 back, 0 between steps, 0.0 steps a second"),
            "stands still": clock([180.4] * 12, "0 forward, 170 still, 0 back, 170 between steps, 0.0 steps a second"),
            "goes back once": clock(CLOCK, "169 forward, 0 still, 1 back, 168 between steps, 60.0 steps a second"),
            "goes back between logged readings": clock(CLOCK[:6] + [CLOCK[2]] + CLOCK[6:]),
            "whole steps only": clock(CLOCK, "170 forward, 0 still, 0 back, 0 between steps, 60.0 steps a second"),
            "seconds, not steps": clock([3 + 0.25 * i for i in range(12)], "170 forward, 0 still, 0 back, 168 between steps, 1.0 steps a second"),
            "answers outside the motion tier": clock(CLOCK, outside=12.5),
            "never read": [END],
        }.items():
            with self.subTest(why):
                self.assertEqual(self.status("codemod-draw-clock", lines), "FAIL")

    def test_the_model_has_the_part_the_mod_turns(self):
        folder = FIXTURES / "codemod-pivot-target"
        script = (folder / "main.luau").read_text(encoding="utf-8")
        model = json.loads((folder / "assets/turntable.gltf").read_text(encoding="utf-8"))
        self.assertIn('asset = "assets/turntable.gltf"', script)
        self.assertIn('PART = "arm"', script)
        self.assertEqual([n["name"] for n in model["nodes"]].count("arm"), 1)

    def test_the_scenarios_load_their_mods(self):
        for name in ("codemod-pivot-target", "codemod-draw-clock"):
            args = self.by_name[name].args
            self.assertEqual(args[args.index("--codemod") + 1], "{repo}/tools/smoke/fixtures/" + name)
            manifest = tomllib.loads((FIXTURES / name / "codemod.toml").read_text(encoding="utf-8"))
            self.assertEqual("codemod-" + manifest["id"], name)


if __name__ == "__main__":
    unittest.main()
