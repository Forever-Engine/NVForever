"""Portable, read-only local mod resolver and isolated Data staging builder.

Resolves declarative `ModScenario` entries against a user's own legally installed mods
described in a gitignored `mods.local.toml`, matching in priority order:
  1. Explicit `[overrides]` path for the scenario id
  2. Direct folder match (`<root>/<id>` or `<root>/<id>/Data`)
  3. MO2 `meta.ini` `modid=<nexus_id>` match across `mod_roots`
  4. Required plugin filename (`.esp`/`.esm`) or Data-relative script/INI marker match

Never writes into the game's `Data` folder or any installed mod folder.
"""
from __future__ import annotations

import os
import re
import shutil
import subprocess
import tomllib
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from .schema import ModScenario

VANILLA_PREFIXES = (
    "fallout",
    "update",
    "deadmoney",
    "honesthearts",
    "oldworldblues",
    "lonesomeroad",
    "gunrunnersarsenal",
)
VANILLA_ESMS = (
    "FalloutNV.esm",
    "DeadMoney.esm",
    "HonestHearts.esm",
    "OldWorldBlues.esm",
    "LonesomeRoad.esm",
    "GunRunnersArsenal.esm",
)
META_MODID_RE = re.compile(r"(?im)^\s*modid\s*=\s*(\d+)\s*$")


@dataclass
class LocalConfig:
    vanilla_data: Path | None = None
    mod_roots: list[Path] = field(default_factory=list)
    mo2_profiles: dict[str, Path] = field(default_factory=dict)
    overrides: dict[str, Path] = field(default_factory=dict)
    ref_images_dir: Path | None = None
    exe: Path | None = None
    fnvtool: Path | None = None


def load_local_config(path: Path | None) -> LocalConfig:
    """Load `mods.local.toml` overlaid with `NVF_MODCOMPAT_*` / `NVF_DATA` env vars."""
    cfg = LocalConfig()
    if path is not None and path.is_file():
        data: dict[str, Any] = tomllib.loads(path.read_text(encoding="utf-8"))
        paths = data.get("paths") or {}
        if paths.get("vanilla_data"):
            cfg.vanilla_data = Path(paths["vanilla_data"])
        for root in paths.get("mod_roots") or []:
            cfg.mod_roots.append(Path(root))
        if paths.get("ref_images_dir"):
            cfg.ref_images_dir = Path(paths["ref_images_dir"])
        if paths.get("exe"):
            cfg.exe = Path(paths["exe"])
        if paths.get("fnvtool"):
            cfg.fnvtool = Path(paths["fnvtool"])
        for k, v in (data.get("mo2_profiles") or {}).items():
            cfg.mo2_profiles[str(k)] = Path(v)
        for k, v in (data.get("overrides") or {}).items():
            cfg.overrides[str(k)] = Path(v)

    if os.environ.get("NVF_DATA") and cfg.vanilla_data is None:
        cfg.vanilla_data = Path(os.environ["NVF_DATA"])
    if os.environ.get("NVF_MODS_DIR"):
        p = Path(os.environ["NVF_MODS_DIR"])
        if p not in cfg.mod_roots:
            cfg.mod_roots.insert(0, p)
    if os.environ.get("NVF_EXE") and cfg.exe is None:
        cfg.exe = Path(os.environ["NVF_EXE"])
    if os.environ.get("NVF_FNVTOOL") and cfg.fnvtool is None:
        cfg.fnvtool = Path(os.environ["NVF_FNVTOOL"])
    return cfg


@dataclass
class FolderIndex:
    """Pre-indexed view of all candidate mod folders under `mod_roots`."""

    by_slug: dict[str, Path] = field(default_factory=dict)
    by_nexus_id: dict[int, list[Path]] = field(default_factory=dict)
    by_plugin: dict[str, list[Path]] = field(default_factory=dict)
    all_folders: list[Path] = field(default_factory=list)


def _norm_key(name: str) -> str:
    return re.sub(r"[^a-z0-9]+", "_", name.lower()).strip("_")


def _content_root(folder: Path) -> Path:
    data = folder / "Data"
    return data if data.is_dir() else folder


def build_folder_index(mod_roots: list[Path]) -> FolderIndex:
    """Walk one level under each configured mod root and index slug, `meta.ini`, and plugins."""
    idx = FolderIndex()
    for root in mod_roots:
        if not root.is_dir():
            continue
        try:
            children = sorted(root.iterdir(), key=lambda p: p.name.lower())
        except OSError:
            continue
        for child in children:
            if not child.is_dir():
                continue
            idx.all_folders.append(child)
            slug = _norm_key(child.name)
            idx.by_slug.setdefault(slug, child)
            # Check MO2 meta.ini
            meta = child / "meta.ini"
            if meta.is_file():
                try:
                    m = META_MODID_RE.search(meta.read_text(encoding="utf-8", errors="replace"))
                    if m:
                        idx.by_nexus_id.setdefault(int(m.group(1)), []).append(child)
                except OSError:
                    pass
            # Also extract Nexus ID from Vortex-style folder names `Mod Name-12345-1-0-...`
            vm = re.search(r"-(\d{4,6})-\d", child.name)
            if vm:
                idx.by_nexus_id.setdefault(int(vm.group(1)), []).append(child)
            # Index top-level plugins inside child or child/Data
            croot = _content_root(child)
            try:
                for item in croot.iterdir():
                    if item.is_file() or item.is_symlink():
                        nl = item.name.lower()
                        if nl.endswith((".esp", ".esm", ".esl")):
                            idx.by_plugin.setdefault(nl, []).append(child)
            except OSError:
                pass
    return idx


def _has_required_file(folder: Path, rel_path: str) -> bool:
    croot = _content_root(folder)
    parts = [p for p in rel_path.replace("\\", "/").split("/") if p]
    if parts and parts[0].lower() == "data":
        parts = parts[1:]
    cur = croot
    for part in parts:
        if not cur.is_dir():
            return False
        direct = cur / part
        if direct.exists() or direct.is_symlink():
            cur = direct
            continue
        # Case-insensitive fallback for Linux filesystems
        try:
            hit = next((p for p in cur.iterdir() if p.name.lower() == part.lower()), None)
        except OSError:
            hit = None
        if hit is None:
            return False
        cur = hit
    return cur.exists() or cur.is_symlink()


@dataclass(frozen=True)
class ResolvedMod:
    scenario_id: str
    folder: Path
    content_root: Path
    matched_by: str
    plugins: tuple[str, ...]


def _meets_requirements(folder: Path, scenario: ModScenario) -> bool:
    """Verify every declared required plugin and Data-relative file exists in `folder`."""
    for req_plug in scenario.required_plugins:
        if not _has_required_file(folder, req_plug):
            return False
    for req_file in scenario.required_files:
        if not _has_required_file(folder, req_file):
            return False
    return True


def resolve_mod(scenario: ModScenario, cfg: LocalConfig, index: FolderIndex) -> ResolvedMod | None:
    """Resolve one scenario to a local mod folder, or None if absent."""
    # Every candidate (including explicit overrides and slug matches) must
    # satisfy all declared required_plugins and required_files.
    chosen: Path | None = None
    reason = ""

    if scenario.id in cfg.overrides:
        cand = cfg.overrides[scenario.id]
        if cand.is_dir() and _meets_requirements(cand, scenario):
            chosen = cand
            reason = "override"
        else:
            # An explicit override that fails declared requirements must not silently fall back
            # or pass as a false positive.
            return None
    elif scenario.id in index.by_slug and _meets_requirements(index.by_slug[scenario.id], scenario):
        chosen = index.by_slug[scenario.id]
        reason = "slug"
    elif scenario.nexus_id is not None and scenario.nexus_id in index.by_nexus_id:
        for cand in index.by_nexus_id[scenario.nexus_id]:
            if _meets_requirements(cand, scenario):
                chosen = cand
                reason = f"nexus_id:{scenario.nexus_id}"
                break
    if chosen is None and scenario.required_plugins:
        for req in scenario.required_plugins:
            for cand in index.by_plugin.get(req.lower(), []):
                if _meets_requirements(cand, scenario):
                    chosen = cand
                    reason = f"plugin:{req}"
                    break
            if chosen is not None:
                break
    if chosen is None and scenario.required_files:
        for folder in index.all_folders:
            if _meets_requirements(folder, scenario):
                chosen = folder
                reason = "required_files"
                break

    if chosen is None:
        return None

    croot = _content_root(chosen)
    plugins: list[str] = []
    # Collect matching required plugins first, then any additional non-vanilla plugins in folder
    avail: dict[str, str] = {}
    try:
        for item in sorted(croot.iterdir(), key=lambda p: p.name.lower()):
            if item.is_file() or item.is_symlink():
                nl = item.name.lower()
                if nl.endswith((".esp", ".esm", ".esl")) and not any(nl.startswith(vp) for vp in VANILLA_PREFIXES):
                    avail[nl] = item.name
    except OSError:
        pass
    for req in scenario.required_plugins:
        if req.lower() in avail and avail[req.lower()] not in plugins:
            plugins.append(avail[req.lower()])
    for actual in avail.values():
        if actual not in plugins:
            plugins.append(actual)

    return ResolvedMod(
        scenario_id=scenario.id,
        folder=chosen,
        content_root=croot,
        matched_by=reason,
        plugins=tuple(plugins),
    )


def _safe_link(src: Path, dst: Path) -> None:
    try:
        os.symlink(src, dst, target_is_directory=src.is_dir())
        return
    except OSError:
        pass
    if src.is_dir() and os.name == "nt":
        subprocess.run(
            ["cmd", "/c", "mklink", "/J", str(dst), str(src)],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        return
    try:
        os.link(src, dst)
    except OSError:
        if src.is_dir():
            shutil.copytree(src, dst)
        else:
            shutil.copy2(src, dst)


def stage_isolated_data(
    vanilla_data: Path,
    mod_content_roots: list[Path],
    dst_data: Path,
) -> list[str]:
    """Stage a read-only symlinked Data folder from vanilla + mod layers."""
    # Returns the ordered list of base ESMs present in dst_data.
    if dst_data.exists():
        shutil.rmtree(dst_data)
    dst_data.mkdir(parents=True, exist_ok=True)

    present_base: list[str] = []
    for item in sorted(vanilla_data.iterdir(), key=lambda p: p.name.lower()):
        nl = item.name.lower()
        if nl.endswith((".bsa", ".esm")) and nl.startswith(VANILLA_PREFIXES):
            _safe_link(item, dst_data / item.name)
    for esm in VANILLA_ESMS:
        if (dst_data / esm).exists():
            present_base.append(esm)

    for src_root in mod_content_roots:
        if not src_root.is_dir():
            continue
        for root, _dirs, files in os.walk(src_root):
            for fn in files:
                src = Path(root) / fn
                rel = src.relative_to(src_root)
                if len(rel.parts) == 1 and rel.name.lower().endswith((".bsa", ".esm")) and rel.name.lower().startswith(VANILLA_PREFIXES):
                    continue
                if len(rel.parts) == 1 and rel.name.lower() == "meta.ini":
                    continue
                dst = dst_data / rel
                dst.parent.mkdir(parents=True, exist_ok=True)
                if dst.exists() or dst.is_symlink():
                    dst.unlink()
                _safe_link(src, dst)

    return present_base
