"""Unit tests for the declarative mod compatibility harness (`tools/smoke/modcompat`)."""
from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SMOKE_DIR = Path(__file__).resolve().parent.parent
if str(SMOKE_DIR) not in sys.path:
    sys.path.insert(0, str(SMOKE_DIR))

from modcompat.cli import resolve_dependencies
from modcompat.resolver import LocalConfig, ResolvedMod, build_folder_index, resolve_mod
from modcompat.runner import export_sanitized_catalog, judge_scenario, parse_logs_and_modlogs, run_static_check
from modcompat.schema import (
    ModScenario,
    check_clean_text,
    load_modlists,
    load_scenarios,
    plan_for_paths,
    verify_suite,
)


class ModCompatSuiteTests(unittest.TestCase):
    def test_committed_scenarios_and_modlists_verify_clean(self) -> None:
        root = SMOKE_DIR / "modcompat" / "scenarios"
        scenarios, modlists, errors = verify_suite(root)
        self.assertEqual(errors, [], f"verify errors: {errors}")
        self.assertGreaterEqual(len(scenarios), 250)
        canaries = [s for s in scenarios if s.tier == "canary"]
        self.assertGreaterEqual(len(canaries), 20)
        self.assertGreaterEqual(len(modlists), 6)

    def test_clean_text_rejects_private_paths_and_machine_names(self) -> None:
        self.assertEqual(check_clean_text("Clean scenario note for Mod X", "test"), [])
        bad = check_clean_text(r"Failed on D:\example\local\foo", "test")
        self.assertTrue(bad, "private path must be flagged")
        bad_host = check_clean_text("Tested on DESKTOP-EXAMPLE at 10.0.0.42", "test")
        self.assertGreaterEqual(len(bad_host), 2)

    def test_plan_for_paths_selects_matching_scenarios(self) -> None:
        scenarios = load_scenarios(SMOKE_DIR / "modcompat" / "scenarios")
        hits = plan_for_paths(scenarios, ["engine/nvforever/src/flashlight_ini.rs"])
        hit_ids = {s.id for s in hits}
        self.assertIn("better_flashlight_nvse", hit_ids)

    def test_portable_resolver_matches_override_meta_ini_plugin_and_files(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            mods = root / "mods"
            mods.mkdir()

            # 1. Match via MO2 meta.ini modid
            m_meta = mods / "Custom Folder Name"
            m_meta.mkdir()
            (m_meta / "meta.ini").write_text("[General]\nmodid=81641\nversion=1.0\n", encoding="utf-8")
            (m_meta / "OpticsTest.esp").write_bytes(b"TES4")

            # 2. Match via required plugin filename
            m_plug = mods / "Unrelated Name"
            (m_plug / "Data").mkdir(parents=True)
            (m_plug / "Data" / "SyntheticMod.esp").write_bytes(b"TES4")

            # 3. Match via Data-relative required_files (ESPless ScriptRunner)
            m_sr = mods / "ESPless Folder"
            (m_sr / "NVSE" / "Plugins" / "Scripts").mkdir(parents=True)
            (m_sr / "NVSE" / "Plugins" / "Scripts" / "ln_Synthetic.txt").write_text("; synthetic\n", encoding="utf-8")

            # 4. Explicit override
            m_ov = root / "explicit_override_dir"
            m_ov.mkdir()

            cfg = LocalConfig(mod_roots=[mods], overrides={"ov_mod": m_ov})
            idx = build_folder_index(cfg.mod_roots)

            r1 = resolve_mod(ModScenario(id="opt_mod", name="Optics", nexus_id=81641), cfg, idx)
            self.assertIsNotNone(r1)
            assert r1 is not None
            self.assertEqual(r1.folder, m_meta)
            self.assertEqual(r1.matched_by, "nexus_id:81641")
            self.assertEqual(r1.plugins, ("OpticsTest.esp",))

            r2 = resolve_mod(ModScenario(id="plug_mod", name="Plug", required_plugins=("SyntheticMod.esp",)), cfg, idx)
            self.assertIsNotNone(r2)
            assert r2 is not None
            self.assertEqual(r2.folder, m_plug)
            self.assertEqual(r2.content_root, m_plug / "Data")

            r3 = resolve_mod(
                ModScenario(id="sr_mod", name="SR", required_files=("nvse/plugins/scripts/ln_Synthetic.txt",)),
                cfg,
                idx,
            )
            self.assertIsNotNone(r3)
            assert r3 is not None
            self.assertEqual(r3.folder, m_sr)

            r4 = resolve_mod(ModScenario(id="ov_mod", name="Ov"), cfg, idx)
            self.assertIsNotNone(r4)
            assert r4 is not None
            assert r4.matched_by == "override"

            # Negative controls: override or slug folder missing declared requirements MUST be rejected
            r_bad_ov = resolve_mod(
                ModScenario(
                    id="ov_mod",
                    name="OvBad",
                    required_plugins=("Missing.esp",),
                    required_files=("nvse/plugins/scripts/ln_Missing.txt",),
                ),
                cfg,
                idx,
            )
            self.assertIsNone(r_bad_ov, "override missing required_plugins/required_files must not resolve")

            m_slug = mods / "slug_mod"
            m_slug.mkdir()
            idx2 = build_folder_index(cfg.mod_roots)
            r_bad_slug = resolve_mod(
                ModScenario(id="slug_mod", name="SlugBad", required_plugins=("Absent.esp",)),
                cfg,
                idx2,
            )
            self.assertIsNone(r_bad_slug, "slug match missing required_plugins must not resolve")

    def test_static_check_with_zero_plugins_is_inapplicable_never_verified_static(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            sc = ModScenario(id="espless_mod", name="ESPless Mod", tier="canary")
            resolved = ResolvedMod(
                scenario_id=sc.id,
                folder=root,
                content_root=root,
                matched_by="override",
                plugins=(),
            )
            row = run_static_check(
                sc,
                resolved,
                fnvtool=root / "fake_fnvtool",
                repo=SMOKE_DIR.parent.parent,
                vanilla_data=root,
                out_dir=root / "out",
            )
            self.assertEqual(row["verdict"], "INAPPLICABLE")
            self.assertEqual(row["plugins_checked"], 0)
            self.assertEqual(row["check_depth"], "none")

            report = {"nvf_commit": "abc1234", "results": [row]}
            cat = export_sanitized_catalog([sc], [], report, repo=SMOKE_DIR.parent.parent, out_dir=root / "cat")
            self.assertEqual(cat["mods"][0]["status"], "untested", "zero-plugin static check must never become verified_static")

            # Also verify a plugin-bearing mod whose fnvtool report has 0 matching plugin rows
            # (e.g. a data-only ESP with no compiled script units) returns INAPPLICABLE -> untested.
            vanilla = root / "vanilla"
            vanilla.mkdir()
            mod_dir = root / "data_only_mod"
            mod_dir.mkdir()
            (mod_dir / "DataOnly.esp").write_bytes(b"TES4")
            sc_data = ModScenario(id="data_only", name="Data Only ESP", tier="canary", required_plugins=("DataOnly.esp",))
            res_data = ResolvedMod(
                scenario_id=sc_data.id,
                folder=mod_dir,
                content_root=mod_dir,
                matched_by="override",
                plugins=("DataOnly.esp",),
            )
            fake_proc = subprocess.CompletedProcess(
                args=["fnvtool"],
                returncode=0,
                stdout=json.dumps({"schema": "fnv.ext.connections/1", "plugins": []}),
                stderr="",
            )
            with mock.patch("modcompat.runner.subprocess.run", return_value=fake_proc):
                row2 = run_static_check(
                    sc_data,
                    res_data,
                    fnvtool=root / "fake_fnvtool",
                    repo=SMOKE_DIR.parent.parent,
                    vanilla_data=vanilla,
                    out_dir=root / "out_data_only",
                )
            self.assertEqual(row2["verdict"], "INAPPLICABLE")
            self.assertEqual(row2["plugins_requested"], 1)
            self.assertEqual(row2["plugins_checked"], 0)
            cat2 = export_sanitized_catalog([sc_data], [], {"nvf_commit": "abc1234", "results": [row2]}, repo=SMOKE_DIR.parent.parent, out_dir=root / "cat2")
            self.assertEqual(cat2["mods"][0]["status"], "untested", "empty connections report must never become verified_static")

    def test_resolve_dependencies_enforces_missing_and_orders_plugins(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            mods = root / "mods"
            (mods / "dep_a").mkdir(parents=True)
            (mods / "dep_a" / "DepA.esm").write_bytes(b"TES4")
            (mods / "mod_b").mkdir(parents=True)
            (mods / "mod_b" / "ModB.esp").write_bytes(b"TES4")

            sc_a = ModScenario(id="dep_a", name="Dep A", required_plugins=("DepA.esm",))
            sc_missing = ModScenario(id="dep_missing", name="Dep Missing", required_plugins=("MissingDep.esm",))
            sc_native = ModScenario(id="dep_native", name="Native Built-in", tier="native_builtin")
            sc_oos = ModScenario(id="dep_oos", name="Out of Scope Shader", tier="out_of_scope")
            sc_b_ok = ModScenario(id="mod_b", name="Mod B", required_plugins=("ModB.esp",), depends_on=("dep_a", "dep_native"))
            sc_b_bad = ModScenario(id="mod_b2", name="Mod B2", required_plugins=("ModB.esp",), depends_on=("dep_a", "dep_missing"))
            sc_b_oos = ModScenario(id="mod_b3", name="Mod B3", required_plugins=("ModB.esp",), depends_on=("dep_a", "dep_oos"))
            by_id = {s.id: s for s in (sc_a, sc_missing, sc_native, sc_oos, sc_b_ok, sc_b_bad, sc_b_oos)}

            cfg = LocalConfig(mod_roots=[mods])
            idx = build_folder_index(cfg.mod_roots)

            roots, plugs, missing = resolve_dependencies(sc_b_ok, by_id, cfg, idx)
            self.assertEqual(missing, [])
            self.assertEqual(roots, [mods / "dep_a"])
            self.assertEqual(plugs, ["DepA.esm"])

            _, _, missing2 = resolve_dependencies(sc_b_bad, by_id, cfg, idx)
            self.assertEqual(missing2, ["dep_missing"])

            _, _, missing3 = resolve_dependencies(sc_b_oos, by_id, cfg, idx)
            self.assertEqual(missing3, ["dep_oos (out_of_scope)"], "out_of_scope dependency must never be treated as satisfied")

    def test_verdict_judge_enforces_cold_load_markers_and_budgets(self) -> None:
        sc = ModScenario(id="m", name="M", expect=("CANARY_OK=1",), forbid=("FATAL_MARKER",), cold_reload=True)
        good_metrics = {
            "errors": 0, "panics": 0, "compile_errors": 0, "unknown_fn": 0,
            "stub_calls": 0, "failed_calls": 0, "cold_loaded": True,
            "combined_text": "INFO CANARY_OK=1\nload: restored quicksave.nvfsave\n",
        }
        v, reasons = judge_scenario(sc, rc=0, timed_out=False, metrics=good_metrics, image_diffs=[])
        self.assertEqual((v, reasons), ("PASS", []))

        no_cold = dict(good_metrics, cold_loaded=False)
        v2, r2 = judge_scenario(sc, rc=0, timed_out=False, metrics=no_cold, image_diffs=[])
        self.assertEqual(v2, "REGRESSED")
        self.assertTrue(any("cold --load" in r for r in r2))

        v3, _ = judge_scenario(sc, rc=1, timed_out=False, metrics=good_metrics, image_diffs=[])
        self.assertEqual(v3, "CRASH")

        v4, _ = judge_scenario(sc, rc=None, timed_out=True, metrics=good_metrics, image_diffs=[])
        self.assertEqual(v4, "TIMEOUT")

    def test_log_parser_and_sanitized_catalog_export(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            out = Path(td)
            log = out / "run.log"
            log.write_text(
                "2026-12-26T10:00:00Z INFO load: restored quicksave.nvfsave\n"
                "2026-12-26T10:00:01Z WARN wgpu_hal::vulkan::instance GENERAL [Loader Message] ReShade64.dll\n",
                encoding="utf-8",
            )
            modlog = out / "modlog.json"
            modlog.write_text(
                json.dumps({"run": {"sessions": [{"reported_exit_counts": {"stub_calls": 0, "failed_calls": 0}, "log_records": {"compile_error": 0}}]}}),
                encoding="utf-8",
            )
            m = parse_logs_and_modlogs([log], [modlog])
            self.assertEqual(m["errors"], 0)
            self.assertTrue(m["cold_loaded"])

            root = SMOKE_DIR / "modcompat" / "scenarios"
            scenarios = load_scenarios(root)
            modlists = load_modlists(root)
            export_sanitized_catalog(scenarios[:5], modlists[:1], None, repo=SMOKE_DIR.parent.parent, out_dir=out / "cat")
            self.assertTrue((out / "cat" / "compat-index.json").is_file())
            self.assertTrue((out / "cat" / "SHA256SUMS.txt").is_file())


if __name__ == "__main__":
    unittest.main()
