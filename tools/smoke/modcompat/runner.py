"""Cross-platform declarative execution engine, verdict judge, and catalog exporter."""
from __future__ import annotations

import contextlib
import datetime as dt
import hashlib
import json
import os
import re
import signal
import subprocess
import sys
import time
from collections.abc import Iterator
from pathlib import Path
from typing import Any

from .resolver import LocalConfig, ResolvedMod, build_folder_index, resolve_mod, stage_isolated_data
from .schema import ModScenario, ModlistSpec, _is_version_only_probe, check_clean_text

ANSI_RE = re.compile(r"\x1b\[[0-9;]*m")
TRACING_LINE_RE = re.compile(
    r"^\s*\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z\s+(?P<level>TRACE|DEBUG|INFO|WARN|ERROR|FATAL)\b"
)
UNPREFIXED_ERROR_RE = re.compile(r"^\s*(?:\[\s*(?:ERROR|FATAL)\s*\]|(?:ERROR|FATAL)\b)")
UNKNOWN_FN_RE = re.compile(r"unknown (?:script )?function|unrecognized function|unknown command", re.I)
NVFSAVE_RE = re.compile(r"\.nvfsave\b", re.I)

try:
    from PIL import Image, ImageChops  # type: ignore

    HAS_PIL = True
except Exception:
    HAS_PIL = False


def is_engine_error_line(line: str, next_line: str = "") -> bool:
    """True only for genuine tracing ERROR/FATAL lines, ignoring external loader noise."""
    if "ReShade64.dll" in line or "objects: (type: INSTANCE" in line:
        return False
    if "wgpu_hal::vulkan::instance" in line and "GENERAL [Loader Message" in line:
        if "ReShade64.dll" in next_line or "loader_get_json: Failed to open JSON file" in next_line:
            return False
    m = TRACING_LINE_RE.match(line)
    if m:
        return m.group("level") in ("ERROR", "FATAL")
    return bool(UNPREFIXED_ERROR_RE.match(line))


def kill_process_tree(pid: int) -> None:
    if os.name == "nt":
        try:
            subprocess.run(
                ["taskkill", "/F", "/T", "/PID", str(pid)],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                timeout=15,
            )
        except Exception:
            pass
    else:
        try:
            os.killpg(os.getpgid(pid), signal.SIGKILL)
        except Exception:
            try:
                os.kill(pid, signal.SIGKILL)
            except Exception:
                pass


@contextlib.contextmanager
def acquire_smoke_slot(repo: Path, *, use_locks: bool = True) -> Iterator[None]:
    """Acquire a shared machine smoke slot via `tools/smoke/smoke/slots.py` before launching."""
    if not use_locks:
        yield
        return
    smoke_root = str(Path(__file__).resolve().parent.parent)
    if smoke_root not in sys.path:
        sys.path.insert(0, smoke_root)
    from smoke import slots as smoke_slots
    from smoke.runner import default_lock_paths

    paths = default_lock_paths(repo)
    if not paths:
        yield
        return
    pool = smoke_slots.Slots(paths[-1], paths[:-1], count=smoke_slots.default_count(), want=1)
    slot = None
    try:
        slot = pool.acquire()
        yield
    finally:
        try:
            if slot is not None:
                pool.release(slot)
        finally:
            pool.finish()


def run_with_timeout(
    cmd: list[str],
    *,
    cwd: Path,
    env: dict[str, str],
    log_path: Path,
    timeout_s: int,
    use_smoke_slot: bool = False,
) -> tuple[int | None, float, bool]:
    with acquire_smoke_slot(cwd, use_locks=use_smoke_slot):
        t0 = time.monotonic()
        kwargs: dict[str, Any] = {}
        if os.name == "nt":
            kwargs["creationflags"] = subprocess.CREATE_NEW_PROCESS_GROUP
        else:
            kwargs["start_new_session"] = True
        with log_path.open("wb") as lf:
            proc = subprocess.Popen(cmd, cwd=str(cwd), env=env, stdout=lf, stderr=subprocess.STDOUT, **kwargs)
            try:
                rc = proc.wait(timeout=timeout_s)
                return rc, round(time.monotonic() - t0, 2), False
            except subprocess.TimeoutExpired:
                kill_process_tree(proc.pid)
                try:
                    proc.wait(timeout=10)
                except Exception:
                    pass
                return None, round(time.monotonic() - t0, 2), True


def parse_logs_and_modlogs(log_paths: list[Path], modlog_jsons: list[Path]) -> dict[str, Any]:
    errors = 0
    panics = 0
    unknown_fn = 0
    compile_errors = 0
    stub_calls = 0
    failed_calls = 0
    skipped_scripts = 0
    cold_loaded = False
    clean_chunks: list[str] = []

    for lp in log_paths:
        if not lp.is_file():
            continue
        clean = ANSI_RE.sub("", lp.read_text(encoding="utf-8", errors="replace"))
        clean_chunks.append(clean)
        lines = clean.splitlines()
        for idx, line in enumerate(lines):
            nxt = lines[idx + 1] if idx + 1 < len(lines) else ""
            if is_engine_error_line(line, nxt):
                errors += 1
            m_lvl = TRACING_LINE_RE.match(line)
            if not (m_lvl and m_lvl.group("level") in ("TRACE", "DEBUG", "INFO", "WARN")):
                if re.search(r"\bPANIC\b|panicked at", line, re.I):
                    panics += 1
            if UNKNOWN_FN_RE.search(line):
                unknown_fn += 1
            if NVFSAVE_RE.search(line) and ("load: restored" in line or "load: " in line):
                cold_loaded = True

    for mp in modlog_jsons:
        if not mp.is_file():
            continue
        try:
            doc = json.loads(mp.read_text(encoding="utf-8", errors="replace"))
            for sess in (doc.get("run") or {}).get("sessions") or []:
                rec = sess.get("reported_exit_counts") or {}
                stub_calls += int(rec.get("stub_calls", rec.get("script_errors", 0)) or 0)
                failed_calls += int(rec.get("failed_calls", 0) or 0)
                skipped_scripts += int(rec.get("skipped_scripts", rec.get("skipped_statements", 0)) or 0)
                lr = sess.get("log_records") or {}
                ce = lr.get("compile_error", lr.get("compile_errors", 0))
                compile_errors += len(ce) if isinstance(ce, list) else int(ce or 0)
        except Exception:
            pass

    return {
        "errors": errors,
        "panics": panics,
        "compile_errors": compile_errors,
        "unknown_fn": unknown_fn,
        "stub_calls": stub_calls,
        "failed_calls": failed_calls,
        "skipped_scripts": skipped_scripts,
        "cold_loaded": cold_loaded,
        "combined_text": "\n".join(clean_chunks),
    }


def compare_png_pair(ref_path: Path, cand_path: Path, threshold: float) -> dict[str, Any]:
    if not HAS_PIL:
        return {"file": cand_path.name, "status": "unavailable", "within_threshold": True}
    img_a = Image.open(ref_path).convert("RGB")
    img_b = Image.open(cand_path).convert("RGB")
    if img_a.size != img_b.size:
        img_b = img_b.resize(img_a.size)
    diff = ImageChops.difference(img_a, img_b)
    hist = diff.histogram()
    bins = [hist[i] + hist[256 + i] + hist[512 + i] for i in range(256)]
    total = sum(bins) or 1
    mae = sum(v * c for v, c in enumerate(bins)) / total
    target = total * 0.99
    cum = 0
    p99 = 0.0
    for v, c in enumerate(bins):
        cum += c
        if cum >= target:
            p99 = float(v)
            break
    r_ch, g_ch, b_ch = diff.split()
    mh = ImageChops.lighter(ImageChops.lighter(r_ch, g_ch), b_ch).histogram()
    pct_gt16 = (sum(mh[17:]) / (sum(mh) or 1)) * 100.0
    return {
        "file": cand_path.name,
        "mae": round(mae, 3),
        "p99": round(p99, 2),
        "pct_pixels_gt16": round(pct_gt16, 2),
        "within_threshold": mae <= threshold,
    }


def judge_scenario(
    sc: ModScenario,
    *,
    rc: int | None,
    timed_out: bool,
    metrics: dict[str, Any],
    image_diffs: list[dict[str, Any]],
    fail_on_image_delta: bool = False,
) -> tuple[str, list[str]]:
    """Evaluate strict PASS / REGRESSED / CRASH / TIMEOUT verdict."""
    if timed_out:
        return "TIMEOUT", ["process timed out"]
    if metrics["panics"] > sc.max_panics or (rc is not None and rc != 0):
        reasons = []
        if rc is not None and rc != 0:
            reasons.append(f"exit code {rc}")
        if metrics["panics"] > sc.max_panics:
            reasons.append(f"panics={metrics['panics']} > {sc.max_panics}")
        return "CRASH", reasons

    reasons: list[str] = []
    if metrics["errors"] > sc.max_errors:
        reasons.append(f"errors={metrics['errors']} > {sc.max_errors}")
    if metrics["compile_errors"] > sc.max_compile_errors:
        reasons.append(f"compile_errors={metrics['compile_errors']} > {sc.max_compile_errors}")
    if metrics["unknown_fn"] > sc.max_unknown_fn:
        reasons.append(f"unknown_fn={metrics['unknown_fn']} > {sc.max_unknown_fn}")
    if metrics["stub_calls"] > sc.max_stub_calls:
        reasons.append(f"stub_calls={metrics['stub_calls']} > {sc.max_stub_calls}")
    if metrics["failed_calls"] > sc.max_failed_calls:
        reasons.append(f"failed_calls={metrics['failed_calls']} > {sc.max_failed_calls}")
    if sc.cold_reload and not metrics["cold_loaded"]:
        reasons.append("cold --load save restoration not observed")

    text = metrics.get("combined_text", "")
    for pat in sc.expect:
        if not re.search(pat, text, re.I):
            reasons.append(f"missing expected pattern: {pat}")
    for pat in sc.forbid:
        if re.search(pat, text, re.I):
            reasons.append(f"matched forbidden pattern: {pat}")
    if fail_on_image_delta:
        for d in image_diffs:
            if not d.get("within_threshold", True):
                reasons.append(f"image delta exceeded threshold: {d['file']} (mae={d.get('mae')})")

    return ("REGRESSED" if reasons else "PASS"), reasons


def _find_latest_save(root: Path) -> Path | None:
    if not root.exists():
        return None
    saves = [p for p in root.rglob("*.nvfsave") if p.is_file()]
    if not saves:
        return None
    return max(
        saves,
        key=lambda p: (p.stat().st_mtime, 2 if p.name.lower() == "quicksave.nvfsave" else 0, p.name.lower()),
    )


def _ordered_unique_plugins(*groups: list[str] | tuple[str, ...]) -> list[str]:
    out: list[str] = []
    seen: set[str] = set()
    for group in groups:
        for p in group:
            key = p.lower()
            if key not in seen:
                seen.add(key)
                out.append(p)
    return out


def run_static_check(
    sc: ModScenario,
    resolved: ResolvedMod,
    dep_roots: list[Path] | None = None,
    dep_plugins: list[str] | None = None,
    *,
    fnvtool: Path,
    repo: Path,
    vanilla_data: Path,
    out_dir: Path,
) -> dict[str, Any]:
    """Tier 0 static check via `fnvtool ext connections` (seconds, zero GPU needed)."""
    if not resolved.plugins:
        return {
            "id": sc.id,
            "name": sc.name,
            "tier": "static",
            "verdict": "INAPPLICABLE",
            "reasons": ["no plugins to check statically"],
            "elapsed_s": 0.0,
            "check_depth": "none",
            "plugins_checked": 0,
        }
    out_dir.mkdir(parents=True, exist_ok=True)
    staged_data = out_dir / "staged-data"
    base_plugins = stage_isolated_data(vanilla_data, [*(dep_roots or []), resolved.content_root], staged_data)
    ordered_plugins = _ordered_unique_plugins(base_plugins, dep_plugins or [], resolved.plugins)
    plugin_args = [str(staged_data / p) for p in ordered_plugins]
    cmd = [str(fnvtool), "ext", "connections", str(staged_data), *plugin_args, "--schema", str(repo / "schemas" / "fnv")]
    t0 = time.monotonic()
    proc = subprocess.run(cmd, cwd=str(repo), capture_output=True, text=True, timeout=120)
    elapsed = round(time.monotonic() - t0, 2)
    if proc.returncode != 0:
        return {
            "id": sc.id,
            "name": sc.name,
            "tier": "static",
            "verdict": "CRASH",
            "reasons": [f"fnvtool exit {proc.returncode}"],
            "elapsed_s": elapsed,
            "check_depth": "static",
            "plugins_checked": len(resolved.plugins),
        }
    doc = json.loads(proc.stdout)
    target_set = {p.lower() for p in resolved.plugins}
    plugins_observed = 0
    units_observed = 0
    ce = unk = unh = stubs = 0
    for p in doc.get("plugins") or []:
        if str(p.get("plugin", "")).lower() not in target_set:
            continue
        plugins_observed += 1
        units_observed += int(p.get("units", 0))
        ce += int(p.get("units_kept_bytes", 0))
        for fn in p.get("functions") or []:
            st = fn.get("status")
            if st == "unknown":
                unk += 1
            elif st == "unhandled":
                unh += 1
            elif st == "stub":
                stubs += 1
    if plugins_observed == 0:
        return {
            "id": sc.id,
            "name": sc.name,
            "tier": "static",
            "verdict": "INAPPLICABLE",
            "reasons": ["no compiled script units reported for target plugin(s)"],
            "elapsed_s": elapsed,
            "check_depth": "none",
            "plugins_requested": len(resolved.plugins),
            "plugins_checked": 0,
            "metrics": {"compile_errors": 0, "unknown_fn": 0, "unhandled_fn": 0, "stub_calls": 0, "units": 0},
        }
    reasons = []
    if ce > sc.max_compile_errors:
        reasons.append(f"compile_errors={ce} > {sc.max_compile_errors}")
    if unk + unh > sc.max_unknown_fn:
        reasons.append(f"missing_fn={unk + unh} > {sc.max_unknown_fn}")
    if stubs > sc.max_stub_calls:
        reasons.append(f"stub_calls={stubs} > {sc.max_stub_calls}")
    return {
        "id": sc.id,
        "name": sc.name,
        "tier": "static",
        "verdict": "REGRESSED" if reasons else "PASS",
        "reasons": reasons,
        "elapsed_s": elapsed,
        "check_depth": "static",
        "plugins_requested": len(resolved.plugins),
        "plugins_checked": plugins_observed,
        "metrics": {"compile_errors": ce, "unknown_fn": unk, "unhandled_fn": unh, "stub_calls": stubs, "units": units_observed},
    }


def run_live_scenario(
    sc: ModScenario,
    resolved: ResolvedMod,
    dep_roots: list[Path],
    dep_plugins: list[str] | None = None,
    *,
    exe: Path,
    fnvtool: Path | None,
    repo: Path,
    cfg: LocalConfig,
    out_dir: Path,
    timeout_s: int,
    check_images: bool,
    image_threshold: float,
    fail_on_image_delta: bool,
) -> dict[str, Any]:
    """Execute one declarative live scenario (+ optional cold `--load` pass)."""
    if cfg.vanilla_data is None or not cfg.vanilla_data.is_dir():
        return {"id": sc.id, "name": sc.name, "tier": sc.tier, "verdict": "SKIPPED", "reasons": ["vanilla_data not configured"], "elapsed_s": 0.0}

    out_dir.mkdir(parents=True, exist_ok=True)
    staged_data = out_dir / "staged-data"
    base_esms = stage_isolated_data(cfg.vanilla_data, [*dep_roots, resolved.content_root], staged_data)
    plugins = _ordered_unique_plugins(base_esms, dep_plugins or [], resolved.plugins)

    home_dir = out_dir / "home"
    home_dir.mkdir(parents=True, exist_ok=True)
    base_env = {k: v for k, v in os.environ.items() if not k.startswith(("NVF_", "NVFOREVER_"))}
    base_env.update(
        NVFOREVER_HOME=str(home_dir),
        NVF_REPORTS="0",
        NVF_PLAY_AIDS_FROM_SCRIPTS="1",
        NVF_PLAY_TEST_MUTE="1",
        NVF_PLAY_TEST_SCRIPT_MENUS="off",
        NVF_PLAY_SCRIPT_FUNCTIONS=str(repo / "schemas" / "script" / "functions.json"),
        RUST_LOG="info",
    )

    live_log = out_dir / "01-live.log"
    live_modlog = out_dir / "01-live-modlog.json"
    live_shot = out_dir / "01-live.png"
    live_env = dict(base_env)
    live_env["NVF_PLAY_TEST_MOD_LOG"] = str(live_modlog)
    if sc.console:
        live_env["NVF_PLAY_TEST_CONSOLE"] = ";".join(sc.console)
    if sc.keys:
        live_env["NVF_PLAY_TEST_KEYS"] = ",".join(sc.keys)
    elif sc.cold_reload:
        save_t = max(8.0, sc.run_seconds - 7.0)
        live_env["NVF_PLAY_TEST_KEYS"] = f"{save_t - 1.5:.1f}:escape:0.15,{save_t:.1f}:f5:0.15,{save_t + 2.0:.1f}:f5:0.15"
    if sc.shots:
        live_env["NVF_PLAY_TEST_SHOTS"] = ",".join(s.replace("{out}", str(out_dir)) for s in sc.shots)
    else:
        shot_t = max(5.0, sc.run_seconds * 0.45)
        live_env["NVF_PLAY_TEST_SHOTS"] = f"{shot_t:.1f}:{live_shot}"

    cmd_live = [
        str(exe),
        "--data", str(staged_data),
        "--play",
        "--graphics", "vanilla",
        "--size", "1280x720",
        "--no-voice",
        "--no-music",
        "--run-seconds", str(sc.run_seconds),
        "--esm-schema", str(repo / "schemas" / "fnv"),
        "--nif-schema", str(repo / "schemas" / "nif"),
        "--hour", sc.hour,
        "--cell", sc.cell,
    ]
    if not sc.allow_messages:
        cmd_live.append("--no-messages")
    if sc.pos:
        cmd_live.append(f"--pos={sc.pos}")
    cmd_live.extend(["--plugins", *plugins, *sc.extra_args])

    rc_live, el_live, to_live = run_with_timeout(
        cmd_live, cwd=repo, env=live_env, log_path=live_log, timeout_s=timeout_s, use_smoke_slot=True
    )
    total_elapsed = el_live
    logs = [live_log]
    modlogs: list[Path] = []
    if fnvtool and fnvtool.is_file():
        mj = out_dir / "01-live-fnvtool-modlog.json"
        with mj.open("wb") as mf:
            subprocess.run([str(fnvtool), "ext", "mod-log", str(live_log)], cwd=str(repo), stdout=mf, stderr=subprocess.STDOUT, timeout=30)
        modlogs.append(mj)

    rc_final = rc_live
    timed_out = to_live
    if not to_live and rc_live == 0 and sc.cold_reload:
        save_path = _find_latest_save(home_dir)
        if save_path is not None:
            cold_log = out_dir / "02-coldload.log"
            cold_shot = out_dir / "02-coldload.png"
            cold_env = dict(base_env)
            cold_env["NVF_PLAY_TEST_MOD_LOG"] = str(out_dir / "02-coldload-modlog.json")
            cold_env["NVF_PLAY_TEST_SHOTS"] = f"{max(4.0, sc.cold_run_seconds * 0.6):.1f}:{cold_shot}"
            cmd_cold = [
                str(exe),
                "--data", str(staged_data),
                "--play",
                "--graphics", "vanilla",
                "--size", "1280x720",
                "--no-voice",
                "--no-music",
                "--no-messages",
                "--run-seconds", str(sc.cold_run_seconds),
                "--esm-schema", str(repo / "schemas" / "fnv"),
                "--nif-schema", str(repo / "schemas" / "nif"),
                "--hour", sc.hour,
                "--load", str(save_path),
                "--plugins", *plugins,
                *sc.extra_args,
            ]
            rem = max(30, timeout_s - int(total_elapsed))
            rc_cold, el_cold, to_cold = run_with_timeout(
                cmd_cold, cwd=repo, env=cold_env, log_path=cold_log, timeout_s=rem, use_smoke_slot=True
            )
            total_elapsed = round(total_elapsed + el_cold, 2)
            logs.append(cold_log)
            timed_out = to_cold
            if rc_cold != 0:
                rc_final = rc_cold
            if fnvtool and fnvtool.is_file():
                mj2 = out_dir / "02-coldload-fnvtool-modlog.json"
                with mj2.open("wb") as mf:
                    subprocess.run([str(fnvtool), "ext", "mod-log", str(cold_log)], cwd=str(repo), stdout=mf, stderr=subprocess.STDOUT, timeout=30)
                modlogs.append(mj2)

    metrics = parse_logs_and_modlogs(logs, modlogs)
    image_diffs: list[dict[str, Any]] = []
    if check_images and cfg.ref_images_dir and (cfg.ref_images_dir / sc.id).is_dir():
        ref_dir = cfg.ref_images_dir / sc.id
        for gen_png in sorted(out_dir.glob("*.png")):
            ref_png = ref_dir / gen_png.name
            if ref_png.is_file():
                image_diffs.append(compare_png_pair(ref_png, gen_png, image_threshold))

    verdict, reasons = judge_scenario(
        sc,
        rc=rc_final,
        timed_out=timed_out,
        metrics=metrics,
        image_diffs=image_diffs,
        fail_on_image_delta=fail_on_image_delta,
    )
    return {
        "id": sc.id,
        "name": sc.name,
        "tier": sc.tier,
        "category": sc.category,
        "nexus_id": sc.nexus_id,
        "verdict": verdict,
        "reasons": reasons,
        "elapsed_s": total_elapsed,
        "check_depth": "save_reload" if (sc.cold_reload and metrics["cold_loaded"]) else "live_boot",
        "metrics": {k: v for k, v in metrics.items() if k != "combined_text"},
        "image_diffs": image_diffs,
    }


def _git_head_sha(repo: Path) -> str:
    try:
        out = subprocess.check_output(["git", "-C", str(repo), "rev-parse", "HEAD"], text=True, timeout=5)
        return out.strip()
    except Exception:
        return "unknown"


def _sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def export_sanitized_catalog(
    scenarios: list[ModScenario],
    modlists: list[ModlistSpec],
    run_report: dict[str, Any] | None,
    *,
    repo: Path,
    out_dir: Path,
    nvf_version: str = "",
) -> dict[str, Any]:
    """Generate sanitized `compat-index.json` + `SHA256SUMS.txt` suitable for NVForever-ModCompat."""
    out_dir.mkdir(parents=True, exist_ok=True)
    run_by_id: dict[str, dict[str, Any]] = {}
    if run_report:
        for row in run_report.get("results") or []:
            run_by_id[str(row["id"])] = row

    commit = (run_report or {}).get("nvf_commit") or _git_head_sha(repo)
    generated_at = dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")

    entries: list[dict[str, Any]] = []
    for sc in scenarios:
        res = run_by_id.get(sc.id)
        if sc.tier == "native_builtin":
            status = "native_builtin"
        elif sc.tier == "out_of_scope":
            status = "out_of_scope"
        elif res is not None:
            if res["verdict"] == "PASS":
                depth = res.get("check_depth")
                if depth == "static":
                    status = "verified_static" if int(res.get("plugins_checked", 0)) > 0 else "untested"
                elif depth == "save_reload" and sc.verifies_feature and bool(sc.expect) and not _is_version_only_probe(sc):
                    status = "verified_live"
                else:
                    status = "loads_only"
            elif res["verdict"] == "INAPPLICABLE":
                status = "untested"
            elif res["verdict"] == "SKIPPED":
                status = "skipped"
            else:
                status = "regressed"
        else:
            status = "untested"
        entries.append(
            {
                "id": sc.id,
                "name": sc.name,
                "tier": sc.tier,
                "category": sc.category,
                "mod_type": sc.mod_type,
                "nexus_id": sc.nexus_id,
                "source_url": sc.source_url,
                "modpacks": list(sc.modpacks),
                "required_plugins": list(sc.required_plugins),
                "required_files": list(sc.required_files),
                "status": status,
                "check_depth": res.get("check_depth") if res else "none",
                "tested_nvf_commit": commit if res else None,
                "tested_nvf_version": nvf_version or None,
                "tested_at": generated_at if res else None,
                "notes": sc.notes,
            }
        )

    catalog = {
        "schema": "nvforever.modcompat.catalog/1",
        "generated_at": generated_at,
        "nvf_commit": commit,
        "nvf_version": nvf_version or "main",
        "modlists": [
            {"id": m.id, "name": m.name, "game": m.game, "url": m.url, "role": m.role, "mod_ids": list(m.mod_ids)}
            for m in modlists
        ],
        "mods": entries,
    }
    payload = (json.dumps(catalog, indent=2, ensure_ascii=False) + "\n").encode("utf-8")
    violations = check_clean_text(payload.decode("utf-8"), "compat-index.json")
    if violations:
        raise ValueError(f"Refusing to write unsanitized catalog: {violations}")

    idx_path = out_dir / "compat-index.json"
    idx_path.write_bytes(payload)
    sums_path = out_dir / "SHA256SUMS.txt"
    sums_path.write_text(f"{_sha256_bytes(payload)}  compat-index.json\n", encoding="utf-8", newline="\n")
    return catalog
