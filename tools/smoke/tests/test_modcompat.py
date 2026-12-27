"""Unit tests for the declarative mod compatibility harness (`tools/smoke/modcompat`)."""
from __future__ import annotations

import json
import os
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
            (m_ov / "Override.esp").write_bytes(b"TES4")

            cfg = LocalConfig(mod_roots=[mods], overrides={"ov_mod": m_ov, "empty_reqs": m_ov})
            idx = build_folder_index(cfg.mod_roots)

            r1 = resolve_mod(
                ModScenario(id="opt_mod", name="Optics", nexus_id=81641, required_plugins=("OpticsTest.esp",)),
                cfg,
                idx,
            )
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

            r4 = resolve_mod(ModScenario(id="ov_mod", name="Ov", required_plugins=("Override.esp",)), cfg, idx)
            self.assertIsNotNone(r4)
            assert r4 is not None
            self.assertIsNone(
                resolve_mod(ModScenario(id="empty_reqs", name="No Reqs"), cfg, idx),
                "actionable scenario without required_plugins/required_files must never match",
            )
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

            # live_boot, assertion-less save_reload, AND plugin-version/presence-only probes
            # (verifies_feature=False) must ALL export as loads_only, never verified_live.
            sc_boot = ModScenario(id="m_boot", name="Boot Only", required_plugins=("Boot.esp",))
            sc_ver = ModScenario(id="m_ver", name="Version Query", required_plugins=("Ver.esp",), expect=("CANARY_VER=1",))
            sc_feat = ModScenario(
                id="m_feat", name="Gameplay Feature", required_plugins=("Feat.esp",),
                expect=("FEATURE_OK=1",), verifies_feature=True,
            )
            report = {
                "nvf_commit": "deadbeef",
                "results": [
                    {"id": "m_boot", "verdict": "PASS", "check_depth": "live_boot"},
                    {"id": "m_ver", "verdict": "PASS", "check_depth": "save_reload"},
                    {"id": "m_feat", "verdict": "PASS", "check_depth": "save_reload"},
                ],
            }
            cat = export_sanitized_catalog([sc_boot, sc_ver, sc_feat], [], report, repo=SMOKE_DIR.parent.parent, out_dir=out / "cat2")
            by_id = {m["id"]: m["status"] for m in cat["mods"]}
            self.assertEqual(by_id["m_boot"], "loads_only")
            self.assertEqual(by_id["m_ver"], "loads_only")
            self.assertEqual(by_id["m_feat"], "verified_live")

    def test_preorder_pack_masters_in_vanilla_prefixes_and_smoke_slot_hook(self) -> None:
        from modcompat.resolver import VANILLA_ESMS, VANILLA_PREFIXES
        from modcompat.runner import acquire_smoke_slot, run_with_timeout

        for pack_prefix, pack_esm in [
            ("classicpack", "ClassicPack.esm"),
            ("mercenarypack", "MercenaryPack.esm"),
            ("tribalpack", "TribalPack.esm"),
            ("caravanpack", "CaravanPack.esm"),
        ]:
            self.assertIn(pack_prefix, VANILLA_PREFIXES)
            self.assertIn(pack_esm, VANILLA_ESMS)

        # Verify run_with_timeout acquires and releases a smoke slot when use_smoke_slot=True.
        events: list[str] = []

        class FakeSlots:
            def __init__(self, *_a: object, **_kw: object) -> None:
                events.append("init")

            def acquire(self) -> str:
                events.append("acquire")
                return "slot-1"

            def release(self, slot: str) -> None:
                events.append(f"release:{slot}")

            def finish(self) -> None:
                events.append("finish")

        with tempfile.TemporaryDirectory() as td:
            td_path = Path(td)
            log_path = td_path / "cmd.log"
            with mock.patch("smoke.slots.Slots", FakeSlots), mock.patch(
                "smoke.runner.default_lock_paths", return_value=[td_path / "smoke.lock"]
            ):
                rc, _, timed_out = run_with_timeout(
                    [sys.executable, "-c", "print('ok')"],
                    cwd=SMOKE_DIR.parent.parent,
                    env=dict(os.environ),
                    log_path=log_path,
                    timeout_s=15,
                    use_smoke_slot=True,
                )
            self.assertEqual((rc, timed_out), (0, False))
            self.assertEqual(events, ["init", "acquire", "release:slot-1", "finish"])

            # TimeoutError inside pool.acquire() must STILL call pool.finish() (never leak queue ticket)
            # and must NOT call pool.release().
            timeout_events: list[str] = []

            class TimeoutSlots:
                def __init__(self, *_a: object, **_kw: object) -> None:
                    timeout_events.append("init")

                def acquire(self) -> str:
                    timeout_events.append("acquire_timeout")
                    raise TimeoutError("all smoke slots busy")

                def release(self, _slot: str) -> None:
                    timeout_events.append("release")

                def finish(self) -> None:
                    timeout_events.append("finish")

            with mock.patch("smoke.slots.Slots", TimeoutSlots), mock.patch(
                "smoke.runner.default_lock_paths", return_value=[td_path / "smoke.lock"]
            ):
                with self.assertRaises(TimeoutError):
                    with acquire_smoke_slot(SMOKE_DIR.parent.parent, use_locks=True):
                        pass
            self.assertEqual(timeout_events, ["init", "acquire_timeout", "finish"])

    def test_verify_suite_rejects_requirementless_generic_dir_and_dead_globs(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            (root / "extended").mkdir(parents=True)
            (root / "extended" / "bad.toml").write_text(
                '[[scenario]]\n'
                'id = "no_reqs"\n'
                'name = "No Reqs"\n'
                'tier = "extended"\n'
                'paths = ["crates/does_not_exist_anywhere.rs", "engine/nvf-play/src/nonexistent_glob_*"]\n'
                '\n'
                '[[scenario]]\n'
                'id = "generic_dir"\n'
                'name = "Generic Dir"\n'
                'tier = "extended"\n'
                'required_files = ["menus"]\n',
                encoding="utf-8",
            )
            _, _, errs = verify_suite(root, repo_root=SMOKE_DIR.parent.parent)
            self.assertTrue(any("required_plugins or required_files" in e for e in errs))
            self.assertTrue(any("does_not_exist_anywhere.rs" in e for e in errs))
            self.assertTrue(any("nonexistent_glob_*" in e for e in errs))
            self.assertTrue(any("must name a specific file" in e for e in errs))

            # Unrelated folder with an empty menus/ directory must NOT match a file-specific scenario.
            mods = root / "mods"
            unrelated = mods / "mtui"
            (unrelated / "menus").mkdir(parents=True)
            # Unrelated folders with arbitrary .xml / .kf files must NOT match wildcard scenarios.
            other_xml = mods / "Totally Unrelated HUD Mod"
            (other_xml / "menus" / "prefabs").mkdir(parents=True)
            (other_xml / "menus" / "prefabs" / "Unrelated.xml").write_text("<xml/>\n", encoding="utf-8")
            other_kf = mods / "Totally Unrelated Anim Mod"
            (other_kf / "meshes" / "characters" / "_1stperson").mkdir(parents=True)
            (other_kf / "meshes" / "characters" / "_1stperson" / "unrelated.kf").write_bytes(b"KF")
            (other_kf / "meshes" / "AnimGroupOverride" / "OtherPack").mkdir(parents=True)
            (other_kf / "meshes" / "AnimGroupOverride" / "OtherPack" / "unrelated.kf").write_bytes(b"KF")

            cfg = LocalConfig(mod_roots=[mods])
            idx = build_folder_index(cfg.mod_roots)
            sc_mtui = ModScenario(id="mtui", name="MTUI", required_files=("menus/dialog/dialog_menu.xml",))
            sc_dip = ModScenario(id="dynamic_interaction_prompts", name="Dynamic Interaction Prompts", required_files=("menus/prefabs/*.xml",))
            sc_war = ModScenario(id="weapon_animation_replacer_war", name="Weapon Animation Replacer WAR", required_files=("meshes/characters/_1stperson/*.kf",))
            sc_knvse = ModScenario(id="knvse_weapon_anim_packs", name="kNVSE Weapon Animation Overhauls", required_files=("meshes/AnimGroupOverride/**/*.kf",))
            self.assertIsNone(resolve_mod(sc_mtui, cfg, idx))
            self.assertIsNone(resolve_mod(sc_dip, cfg, idx))
            self.assertIsNone(resolve_mod(sc_war, cfg, idx))
            self.assertIsNone(resolve_mod(sc_knvse, cfg, idx))

            # Non-boolean verifies_feature = "false" must raise SchemaError, and
            # verifies_feature = true on a version/presence-only probe must fail verify_suite.
            from modcompat.schema import SchemaError

            bad_bool_root = root / "bad_bool"
            (bad_bool_root / "extended").mkdir(parents=True)
            (bad_bool_root / "extended" / "bad_bool.toml").write_text(
                '[[scenario]]\n'
                'id = "str_bool"\n'
                'name = "String Bool"\n'
                'tier = "extended"\n'
                'required_plugins = ["Foo.esp"]\n'
                'verifies_feature = "false"\n',
                encoding="utf-8",
            )
            with self.assertRaises(SchemaError):
                verify_suite(bad_bool_root, repo_root=SMOKE_DIR.parent.parent)

            ver_feat_root = root / "ver_feat"
            (ver_feat_root / "extended").mkdir(parents=True)
            (ver_feat_root / "extended" / "ver_feat.toml").write_text(
                '[[scenario]]\n'
                'id = "ver_only_feat"\n'
                'name = "Version Only Feature"\n'
                'tier = "extended"\n'
                'required_plugins = ["Foo.esp"]\n'
                'console = ["4:printc \\"CANARY_JIP=%g\\" (GetPluginVersion \\"JIP NVSE Plugin\\")"]\n'
                'expect = ["CANARY_JIP=57"]\n'
                'verifies_feature = true\n',
                encoding="utf-8",
            )
            _, _, errs_vf = verify_suite(ver_feat_root, repo_root=SMOKE_DIR.parent.parent)
            self.assertTrue(any("plugin-presence/version-only" in e for e in errs_vf))

            # Direct export-catalog CLI bypasses verify_suite; version-only verifies_feature=true
            # must STILL export as loads_only (never verified_live).
            from modcompat.cli import main as cli_main

            run_json = root / "direct_run.json"
            run_json.write_text(
                json.dumps({
                    "nvf_commit": "deadbeef",
                    "results": [{"id": "ver_only_feat", "verdict": "PASS", "check_depth": "save_reload"}],
                }),
                encoding="utf-8",
            )
            cat_out = root / "direct_cat"
            rc_exp = cli_main([
                "--scenarios", str(ver_feat_root),
                "export-catalog",
                "--run", str(run_json),
                "--out", str(cat_out),
            ])
            self.assertEqual(rc_exp, 0)
            exported = json.loads((cat_out / "compat-index.json").read_text(encoding="utf-8"))
            exported_by_id = {m["id"]: m["status"] for m in exported["mods"]}
            self.assertEqual(exported_by_id["ver_only_feat"], "loads_only")


if __name__ == "__main__":
    unittest.main()
