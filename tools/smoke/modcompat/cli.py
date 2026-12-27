"""CLI for `python tools/smoke/modcompat <command>`."""
from __future__ import annotations

import argparse
import collections
import datetime as dt
import json
import random
import subprocess
from pathlib import Path
from typing import Any

from .resolver import build_folder_index, load_local_config, resolve_mod
from .runner import _git_head_sha, export_sanitized_catalog, run_live_scenario, run_static_check
from .schema import ModScenario, check_clean_text, load_modlists, load_scenarios, plan_for_paths, verify_suite

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent.parent
SCENARIOS = HERE / "scenarios"


def _changed_files(repo: Path, base: str) -> list[str]:
    out = subprocess.check_output(["git", "-C", str(repo), "diff", "--name-only", base], text=True)
    return [line.strip() for line in out.splitlines() if line.strip()]


def resolve_dependencies(
    sc: ModScenario,
    by_id: dict[str, ModScenario],
    cfg: Any,
    index: Any,
) -> tuple[list[Path], list[str], list[str]]:
    """Resolve declared depends_on transitively in dependency-first order."""
    # Returns (dep_roots, dep_plugins, missing_deps). Native built-ins are
    # satisfied natively; missing or out-of-scope entries go to missing_deps.
    dep_roots: list[Path] = []
    dep_plugins: list[str] = []
    missing: list[str] = []
    visited: set[str] = set()
    seen_roots: set[Path] = set()
    seen_plugins: set[str] = set()

    def _visit(dep_id: str) -> None:
        if dep_id in visited:
            return
        visited.add(dep_id)
        dep_sc = by_id.get(dep_id)
        if dep_sc is None:
            missing.append(dep_id)
            return
        if dep_sc.tier == "native_builtin":
            return
        if dep_sc.tier == "out_of_scope":
            missing.append(f"{dep_id} (out_of_scope)")
            return
        for parent_id in dep_sc.depends_on:
            _visit(parent_id)
        dr = resolve_mod(dep_sc, cfg, index)
        if dr is None:
            missing.append(dep_id)
            return
        if dr.content_root not in seen_roots:
            seen_roots.add(dr.content_root)
            dep_roots.append(dr.content_root)
        for p in dr.plugins:
            key = p.lower()
            if key not in seen_plugins:
                seen_plugins.add(key)
                dep_plugins.append(p)

    for dep_id in sc.depends_on:
        _visit(dep_id)
    return dep_roots, dep_plugins, missing


def _filter_scenarios(scenarios: list[ModScenario], args: argparse.Namespace) -> list[ModScenario]:
    out = list(scenarios)
    if getattr(args, "tier", None):
        out = [s for s in out if s.tier == args.tier]
    if getattr(args, "category", None):
        cat = args.category.lower()
        out = [s for s in out if cat in s.category.lower()]
    if getattr(args, "modlist", None):
        ml = args.modlist.lower()
        out = [s for s in out if any(m.lower() == ml for m in s.modpacks)]
    if getattr(args, "mods", None):
        wanted = {m.strip().lower() for m in args.mods.split(",") if m.strip()}
        out = [s for s in out if s.id.lower() in wanted]
    if getattr(args, "smoke_sample", None):
        rng = random.Random(args.seed)
        k = min(args.smoke_sample, len(out))
        out = sorted(rng.sample(out, k), key=lambda s: s.id)
    return out


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(prog="python tools/smoke/modcompat", description="Declarative NVForever mod compatibility suite")
    p.add_argument("--scenarios", type=Path, default=SCENARIOS)
    p.add_argument("--repo", type=Path, default=REPO)
    sub = p.add_subparsers(dest="cmd", required=True)

    p_list = sub.add_parser("list", help="Summarize committed mod scenarios by tier and category")
    p_list.add_argument("--tier", default=None)
    p_list.add_argument("--category", default=None)
    p_list.add_argument("--modlist", default=None)

    sub.add_parser("verify", help="Validate all scenario and modlist TOML files and clean-room rules")

    p_plan = sub.add_parser("plan", help="List mod scenarios affected by changed files")
    p_plan.add_argument("--changed", default="origin/main")

    p_dry = sub.add_parser("dry-run", help="Check which committed mod scenarios resolve on this machine")
    p_dry.add_argument("--config", type=Path, default=HERE / "mods.local.toml")
    p_dry.add_argument("--tier", default=None)
    p_dry.add_argument("--modlist", default=None)
    p_dry.add_argument("--mods", default=None)

    p_run = sub.add_parser("run", help="Execute static or live declarative mod scenarios")
    p_run.add_argument("--config", type=Path, default=HERE / "mods.local.toml")
    p_run.add_argument("--mode", choices=("live", "static"), default="live")
    p_run.add_argument("--tier", default=None)
    p_run.add_argument("--category", default=None)
    p_run.add_argument("--modlist", default=None)
    p_run.add_argument("--mods", default=None)
    p_run.add_argument("--smoke-sample", type=int, default=None)
    p_run.add_argument("--seed", type=int, default=42)
    p_run.add_argument("--exe", type=Path, default=None)
    p_run.add_argument("--fnvtool", type=Path, default=None)
    p_run.add_argument("--timeout", type=int, default=180)
    p_run.add_argument("--check-images", action="store_true")
    p_run.add_argument("--image-threshold", type=float, default=6.0)
    p_run.add_argument("--fail-on-image-delta", action="store_true")
    p_run.add_argument("--out", type=Path, required=True)

    p_exp = sub.add_parser("export-catalog", help="Export sanitized compat-index.json + SHA256SUMS.txt")
    p_exp.add_argument("--run", type=Path, default=None, help="Optional run report JSON to merge live verdicts from")
    p_exp.add_argument("--nvf-version", default="")
    p_exp.add_argument("--out", type=Path, required=True)
    return p


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    if args.cmd == "verify":
        scenarios, modlists, errors = verify_suite(args.scenarios)
        if errors:
            for e in errors:
                print(f"ERROR: {e}")
            return 1
        print(f"OK: {len(scenarios)} mod scenarios and {len(modlists)} modlists verified clean.")
        return 0

    scenarios = load_scenarios(args.scenarios)
    modlists = load_modlists(args.scenarios)

    if args.cmd == "list":
        picked = _filter_scenarios(scenarios, args)
        tiers = collections.Counter(s.tier for s in picked)
        cats = collections.Counter(s.category for s in picked)
        print(f"Scenarios: {len(picked)} (modlists: {len(modlists)})")
        print("By tier:", dict(tiers))
        print("Top categories:", dict(cats.most_common(12)))
        return 0

    if args.cmd == "plan":
        changed = _changed_files(args.repo, args.changed)
        hit = plan_for_paths(scenarios, changed)
        print(f"Changed files: {len(changed)} -> matched mod scenarios: {len(hit)}")
        for sc in hit:
            print(f"  [{sc.tier}] {sc.id} ({sc.name})")
        return 0

    if args.cmd == "dry-run":
        cfg = load_local_config(args.config)
        index = build_folder_index(cfg.mod_roots)
        picked = _filter_scenarios(scenarios, args)
        found = 0
        missing = 0
        for sc in picked:
            if sc.tier in ("native_builtin", "out_of_scope"):
                continue
            r = resolve_mod(sc, cfg, index)
            if r:
                found += 1
            else:
                missing += 1
        print(f"Resolved: {found} / {found + missing} actionable scenarios (missing locally: {missing})")
        return 0

    if args.cmd == "run":
        cfg = load_local_config(args.config)
        exe = args.exe or cfg.exe
        fnvtool = args.fnvtool or cfg.fnvtool
        if args.mode == "live" and (exe is None or not exe.is_file()):
            print("ERROR: --exe (or NVF_EXE / mods.local.toml paths.exe) is required for live runs.")
            return 2
        if args.mode == "static" and (fnvtool is None or not fnvtool.is_file()):
            print("ERROR: --fnvtool (or NVF_FNVTOOL / mods.local.toml paths.fnvtool) is required for static runs.")
            return 2
        if cfg.vanilla_data is None or not cfg.vanilla_data.is_dir():
            print("ERROR: vanilla_data (NVF_DATA or mods.local.toml paths.vanilla_data) is required.")
            return 2

        index = build_folder_index(cfg.mod_roots)
        by_id = {s.id: s for s in scenarios}
        picked = _filter_scenarios(scenarios, args)
        args.out.mkdir(parents=True, exist_ok=True)
        results: list[dict[str, Any]] = []
        for sc in picked:
            if sc.tier in ("native_builtin", "out_of_scope"):
                results.append({"id": sc.id, "name": sc.name, "tier": sc.tier, "verdict": "SKIPPED", "reasons": [sc.tier], "elapsed_s": 0.0})
                continue
            resolved = resolve_mod(sc, cfg, index)
            if resolved is None:
                results.append({"id": sc.id, "name": sc.name, "tier": sc.tier, "verdict": "SKIPPED", "reasons": ["not installed locally"], "elapsed_s": 0.0})
                continue
            dep_roots, dep_plugins, missing_deps = resolve_dependencies(sc, by_id, cfg, index)
            if missing_deps:
                results.append(
                    {
                        "id": sc.id,
                        "name": sc.name,
                        "tier": sc.tier,
                        "verdict": "SKIPPED",
                        "reasons": [f"missing required dependency: {d}" for d in missing_deps],
                        "elapsed_s": 0.0,
                    }
                )
                continue
            mod_out = args.out / sc.id
            if args.mode == "static":
                assert fnvtool is not None
                row = run_static_check(
                    sc,
                    resolved,
                    dep_roots,
                    dep_plugins,
                    fnvtool=fnvtool,
                    repo=args.repo,
                    vanilla_data=cfg.vanilla_data,
                    out_dir=mod_out,
                )
            else:
                assert exe is not None
                row = run_live_scenario(
                    sc,
                    resolved,
                    dep_roots,
                    dep_plugins,
                    exe=exe,
                    fnvtool=fnvtool,
                    repo=args.repo,
                    cfg=cfg,
                    out_dir=mod_out,
                    timeout_s=args.timeout,
                    check_images=args.check_images,
                    image_threshold=args.image_threshold,
                    fail_on_image_delta=args.fail_on_image_delta,
                )
            results.append(row)
            print(f"  {row['verdict']:9s} {sc.id:36s} ({row['elapsed_s']:.1f}s) {'; '.join(row['reasons'])}", flush=True)

        counts = collections.Counter(r["verdict"] for r in results)
        report: dict[str, Any] = {
            "schema": "nvf.modcompat.run/1",
            "generated_at": dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
            "nvf_commit": _git_head_sha(args.repo),
            "mode": args.mode,
            "summary": dict(counts),
            "results": results,
        }
        raw_json = json.dumps(report, indent=2, ensure_ascii=False) + "\n"
        violations = check_clean_text(raw_json, "MODCOMPAT-REPORT.json")
        if violations:
            print(f"WARNING: report sanitizer flagged {violations}")
        (args.out / "MODCOMPAT-REPORT.json").write_text(raw_json, encoding="utf-8", newline="\n")
        return 1 if (counts.get("REGRESSED", 0) + counts.get("CRASH", 0) + counts.get("TIMEOUT", 0)) > 0 else 0

    if args.cmd == "export-catalog":
        run_report = json.loads(args.run.read_text(encoding="utf-8")) if args.run and args.run.is_file() else None
        cat = export_sanitized_catalog(
            scenarios,
            modlists,
            run_report,
            repo=args.repo,
            out_dir=args.out,
            nvf_version=args.nvf_version,
        )
        print(f"Exported sanitized catalog ({len(cat['mods'])} mods, {len(cat['modlists'])} modlists) to {args.out}")
        return 0

    return 2
