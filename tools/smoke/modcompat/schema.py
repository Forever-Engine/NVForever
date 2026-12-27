"""Declarative TOML schema, loader, clean-room validator, and path planner for modcompat."""
from __future__ import annotations

import fnmatch
import re
import tomllib
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

TIERS = ("canary", "extended", "static", "native_builtin", "out_of_scope")
MOD_TYPES = (
    "esp_esm",
    "espless_scriptrunner",
    "extender_dll",
    "ini_only_dll",
    "ui_xml",
    "anim_knvse",
    "native_engine_fix",
    "shader_out_of_scope",
    "isolated_mod",
)
ID_RE = re.compile(r"^[a-z0-9][a-z0-9_-]*$")

# Generic tokens and patterns that must never appear in committed scenarios or
# exported public catalogs.
FORBIDDEN_PUBLIC_TOKENS: tuple[str, ...] = (
    "\\Users\\",
    "/Users/",
    "/home/",
    "DESKTOP-",
)
WINDOWS_DRIVE_RE = re.compile(r"(?<![A-Za-z0-9_])[A-Za-z]:[\\/]")
PRIVATE_IPV4_RE = re.compile(
    r"\b(?:10\.\d{1,3}\.\d{1,3}\.\d{1,3}|192\.168\.\d{1,3}\.\d{1,3}|172\.(?:1[6-9]|2\d|3[01])\.\d{1,3}\.\d{1,3})\b"
)


class SchemaError(ValueError):
    """Raised when a modcompat TOML scenario or modlist fails validation."""


@dataclass(frozen=True)
class ModScenario:
    id: str
    name: str
    tier: str = "extended"
    category: str = "general"
    mod_type: str = "isolated_mod"
    nexus_id: int | None = None
    source_url: str = ""
    modpacks: tuple[str, ...] = ()
    areas: tuple[str, ...] = ()
    paths: tuple[str, ...] = ()
    required_plugins: tuple[str, ...] = ()
    required_files: tuple[str, ...] = ()
    depends_on: tuple[str, ...] = ()
    # Execution recipe (declarative NVF_PLAY_TEST_* parameters)
    cell: str = "GSDocMitchellHouse"
    pos: str = ""
    hour: str = "12"
    run_seconds: int = 25
    cold_reload: bool = True
    cold_run_seconds: int = 15
    allow_messages: bool = False
    console: tuple[str, ...] = ()
    keys: tuple[str, ...] = ()
    shots: tuple[str, ...] = ()
    extra_args: tuple[str, ...] = ()
    # Budgets and log expectations
    expect: tuple[str, ...] = ()
    forbid: tuple[str, ...] = ()
    max_errors: int = 0
    max_panics: int = 0
    max_compile_errors: int = 0
    max_unknown_fn: int = 0
    max_stub_calls: int = 0
    max_failed_calls: int = 0
    verifies_feature: bool = False
    notes: str = ""
    source_file: str = ""


@dataclass(frozen=True)
class ModlistSpec:
    id: str
    name: str
    game: str
    url: str
    role: str
    mod_ids: tuple[str, ...] = ()


def check_clean_text(text: str, where: str) -> list[str]:
    """Return any clean-room / privacy violations in public text."""
    errors: list[str] = []
    for tok in FORBIDDEN_PUBLIC_TOKENS:
        if tok.lower() in text.lower():
            errors.append(f"{where}: forbidden private token {tok!r}")
    if WINDOWS_DRIVE_RE.search(text):
        errors.append(f"{where}: forbidden Windows drive path")
    if PRIVATE_IPV4_RE.search(text):
        errors.append(f"{where}: forbidden private IPv4 address")
    for ch_idx, ch in enumerate(text):
        o = ord(ch)
        if o < 32 and ch not in ("\n", "\r", "\t"):
            errors.append(f"{where}: control character U+{o:04X} at offset {ch_idx}")
            break
    return errors


def _as_str_tuple(raw: Any, where: str) -> tuple[str, ...]:
    if raw is None:
        return ()
    if not isinstance(raw, list) or not all(isinstance(x, str) for x in raw):
        raise SchemaError(f"{where}: expected list of strings")
    return tuple(raw)


def _as_bool(val: Any, field: str, default: bool = False) -> bool:
    if val is None:
        return default
    if not isinstance(val, bool):
        raise SchemaError(f"{field}: expected boolean, got {type(val).__name__} ({val!r})")
    return val


def _parse_scenario(raw: dict[str, Any], source_file: str) -> ModScenario:
    sid = raw.get("id")
    name = raw.get("name")
    if not isinstance(sid, str) or not ID_RE.match(sid):
        raise SchemaError(f"{source_file}: invalid or missing scenario id {sid!r}")
    if not isinstance(name, str) or not name.strip():
        raise SchemaError(f"{source_file} ({sid}): missing scenario name")

    tier = str(raw.get("tier", "extended"))
    if tier not in TIERS:
        raise SchemaError(f"{source_file} ({sid}): invalid tier {tier!r}; expected one of {TIERS}")

    mod_type = str(raw.get("mod_type", "isolated_mod"))
    if mod_type not in MOD_TYPES:
        raise SchemaError(f"{source_file} ({sid}): invalid mod_type {mod_type!r}")

    nexus_raw = raw.get("nexus_id")
    if nexus_raw is not None and (not isinstance(nexus_raw, int) or nexus_raw <= 0):
        raise SchemaError(f"{source_file} ({sid}): nexus_id must be a positive integer")

    return ModScenario(
        id=sid,
        name=name.strip(),
        tier=tier,
        category=str(raw.get("category", "general")).strip(),
        mod_type=mod_type,
        nexus_id=nexus_raw,
        source_url=str(raw.get("source_url", "")).strip(),
        modpacks=_as_str_tuple(raw.get("modpacks"), f"{sid}.modpacks"),
        areas=_as_str_tuple(raw.get("areas"), f"{sid}.areas"),
        paths=_as_str_tuple(raw.get("paths"), f"{sid}.paths"),
        required_plugins=_as_str_tuple(raw.get("required_plugins"), f"{sid}.required_plugins"),
        required_files=_as_str_tuple(raw.get("required_files"), f"{sid}.required_files"),
        depends_on=_as_str_tuple(raw.get("depends_on"), f"{sid}.depends_on"),
        cell=str(raw.get("cell", "GSDocMitchellHouse")),
        pos=str(raw.get("pos", "")),
        hour=str(raw.get("hour", "12")),
        run_seconds=int(raw.get("run_seconds", 25)),
        cold_reload=_as_bool(raw.get("cold_reload"), f"{sid}.cold_reload", True),
        cold_run_seconds=int(raw.get("cold_run_seconds", 15)),
        allow_messages=_as_bool(raw.get("allow_messages"), f"{sid}.allow_messages", False),
        console=_as_str_tuple(raw.get("console"), f"{sid}.console"),
        keys=_as_str_tuple(raw.get("keys"), f"{sid}.keys"),
        shots=_as_str_tuple(raw.get("shots"), f"{sid}.shots"),
        extra_args=_as_str_tuple(raw.get("extra_args"), f"{sid}.extra_args"),
        expect=_as_str_tuple(raw.get("expect"), f"{sid}.expect"),
        forbid=_as_str_tuple(raw.get("forbid"), f"{sid}.forbid"),
        max_errors=int(raw.get("max_errors", 0)),
        max_panics=int(raw.get("max_panics", 0)),
        max_compile_errors=int(raw.get("max_compile_errors", 0)),
        max_unknown_fn=int(raw.get("max_unknown_fn", 0)),
        max_stub_calls=int(raw.get("max_stub_calls", 0)),
        max_failed_calls=int(raw.get("max_failed_calls", 0)),
        verifies_feature=_as_bool(raw.get("verifies_feature"), f"{sid}.verifies_feature", False),
        notes=str(raw.get("notes", "")).strip(),
        source_file=source_file,
    )


def load_scenarios(scenarios_root: Path) -> list[ModScenario]:
    """Load all scenario TOMLs under `scenarios_root` (canary/ and extended/)."""
    out: list[ModScenario] = []
    seen: dict[str, str] = {}
    for sub in ("canary", "extended"):
        sub_dir = scenarios_root / sub
        if not sub_dir.is_dir():
            continue
        for toml_path in sorted(sub_dir.glob("*.toml")):
            rel = str(toml_path.relative_to(scenarios_root)).replace("\\", "/")
            text = toml_path.read_text(encoding="utf-8")
            violations = check_clean_text(text, rel)
            if violations:
                raise SchemaError("; ".join(violations))
            data = tomllib.loads(text)
            rows = data.get("scenario")
            if isinstance(rows, dict):
                rows = [rows]
            if not isinstance(rows, list) or not rows:
                raise SchemaError(f"{rel}: expected at least one [[scenario]] entry")
            for entry in rows:
                if not isinstance(entry, dict):
                    raise SchemaError(f"{rel}: [[scenario]] entry must be a table")
                sc = _parse_scenario(entry, rel)
                if sc.id in seen:
                    raise SchemaError(f"duplicate scenario id {sc.id!r} in {rel} and {seen[sc.id]}")
                seen[sc.id] = rel
                out.append(sc)
    return out


def load_modlists(scenarios_root: Path) -> list[ModlistSpec]:
    """Load public flagship modlist definitions from `modlists.toml`."""
    path = scenarios_root / "modlists.toml"
    if not path.is_file():
        return []
    text = path.read_text(encoding="utf-8")
    violations = check_clean_text(text, "modlists.toml")
    if violations:
        raise SchemaError("; ".join(violations))
    data = tomllib.loads(text)
    rows = data.get("modlist") or []
    out: list[ModlistSpec] = []
    seen: set[str] = set()
    for entry in rows:
        mid = str(entry.get("id", "")).strip()
        if not ID_RE.match(mid):
            raise SchemaError(f"modlists.toml: invalid modlist id {mid!r}")
        if mid in seen:
            raise SchemaError(f"modlists.toml: duplicate modlist id {mid!r}")
        seen.add(mid)
        out.append(
            ModlistSpec(
                id=mid,
                name=str(entry.get("name", mid)).strip(),
                game=str(entry.get("game", "FNV")).strip(),
                url=str(entry.get("url", "")).strip(),
                role=str(entry.get("role", "")).strip(),
                mod_ids=_as_str_tuple(entry.get("mod_ids"), f"modlist.{mid}.mod_ids"),
            )
        )
    return out


GENERIC_TOP_DIRS = frozenset(
    {
        "menus",
        "textures",
        "meshes",
        "sound",
        "music",
        "video",
        "interface",
        "scripts",
        "nvse",
        "nvse/plugins",
        "config",
        "shaders",
    }
)


VERSION_ONLY_CONSOLE_RE = re.compile(
    r"\b(?:GetNVSEVersion|GetNVSERevision|GetNVSEBeta|GetPluginVersion|IsPluginInstalled)\b",
    re.I,
)


def _repo_path_exists(repo_root: Path, pattern: str) -> bool:
    """Return True only if a literal path exists or a glob matches >= 1 real file in `repo_root`."""
    clean = pattern.replace("\\", "/").strip("/")
    if not clean:
        return False
    # Python 3.11's Path.glob("dir/**") yields directories only; use rglob("*") for trailing /**.
    if clean.endswith("/**"):
        base = repo_root / clean[:-3]
        return base.is_dir() and any(p.is_file() for p in base.rglob("*"))
    if clean == "**":
        return any(p.is_file() for p in repo_root.rglob("*"))
    if any(ch in clean for ch in ("*", "?", "[")):
        return any(p.is_file() for p in repo_root.glob(clean))
    return (repo_root / clean).exists()


def _is_version_only_probe(sc: ModScenario) -> bool:
    """Return True when console assertions only check NVSE/plugin version or presence."""
    if not sc.console:
        return False
    return all(VERSION_ONLY_CONSOLE_RE.search(cmd) is not None for cmd in sc.console)


def _is_specific_required_file(req: str) -> bool:
    """Require a concrete file marker (with file extension), never a bare generic Data directory."""
    clean = req.replace("\\", "/").strip("/")
    if not clean:
        return False
    if clean.lower() in GENERIC_TOP_DIRS:
        return False
    name = clean.split("/")[-1]
    if not name or "." not in name or name.endswith(".") or name.startswith("."):
        return False
    ext = name.rsplit(".", 1)[-1]
    if not ext or any(ch in ext for ch in ("*", "?", "[")):
        return False
    return True


def verify_suite(scenarios_root: Path, repo_root: Path | None = None) -> tuple[list[ModScenario], list[ModlistSpec], list[str]]:
    """Validate all scenarios and modlists, returning `(scenarios, modlists, errors)`."""
    errors: list[str] = []
    scenarios = load_scenarios(scenarios_root)
    modlists = load_modlists(scenarios_root)
    by_id = {s.id: s for s in scenarios}
    if repo_root is None:
        cand = scenarios_root.resolve().parents[3]
        if (cand / "Cargo.toml").is_file():
            repo_root = cand

    for sc in scenarios:
        for dep in sc.depends_on:
            if dep not in by_id:
                errors.append(f"{sc.id}: unknown depends_on {dep!r}")
        if sc.tier == "canary" and not sc.paths:
            errors.append(f"{sc.id}: canary scenario must declare paths for change-based planning")
        if sc.tier in ("canary", "extended") and not sc.required_plugins and not sc.required_files:
            errors.append(f"{sc.id}: actionable scenario must declare required_plugins or required_files")
        for rf in sc.required_files:
            if not _is_specific_required_file(rf):
                errors.append(f"{sc.id}: required_files entry {rf!r} must name a specific file (not a generic directory)")
        if sc.verifies_feature:
            if not sc.expect:
                errors.append(f"{sc.id}: verifies_feature=true requires at least one expect assertion")
            elif _is_version_only_probe(sc):
                errors.append(f"{sc.id}: verifies_feature=true cannot be set on plugin-presence/version-only probes")
        if sc.tier in ("canary", "extended") and sc.run_seconds <= 0:
            errors.append(f"{sc.id}: run_seconds must be > 0")
        if repo_root is not None:
            for pat in sc.paths:
                if not _repo_path_exists(repo_root, pat):
                    errors.append(f"{sc.id}: declared path {pat!r} matches no file in repository")

    for ml in modlists:
        for mid in ml.mod_ids:
            if mid not in by_id:
                errors.append(f"modlist {ml.id}: unknown mod_id {mid!r}")

    return scenarios, modlists, errors


def _path_matches(changed: str, pattern: str) -> bool:
    norm_c = changed.replace("\\", "/").lstrip("./")
    norm_p = pattern.replace("\\", "/").lstrip("./")
    if norm_p.endswith("/"):
        return norm_c.startswith(norm_p)
    if norm_p.endswith("/**"):
        prefix = norm_p[:-3]
        return norm_c == prefix or norm_c.startswith(prefix + "/")
    return fnmatch.fnmatch(norm_c, norm_p)


def plan_for_paths(scenarios: list[ModScenario], changed_files: list[str]) -> list[ModScenario]:
    """Return scenarios whose `paths` globs match at least one changed file."""
    matched: list[ModScenario] = []
    for sc in scenarios:
        if not sc.paths:
            continue
        if any(_path_matches(cf, pat) for cf in changed_files for pat in sc.paths):
            matched.append(sc)
    return matched
