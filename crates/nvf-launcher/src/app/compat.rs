//! Offline mod compatibility assessment, optional `compat-index.json` catalog lookup, and
//! on-demand `fnvtool ext connections` script scan for the launcher's Mods page
//! (`docs/spec-notes/mod-compat-runtime.md`, #6923).

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use nvf_settings_layout::mod_overlap;
use nvf_settings_layout::mod_runtime::{self, CatalogHint, ModAssessment, ScriptScanRow};
use serde::Deserialize;

#[cfg(windows)]
const FNVTOOL_EXE: &str = "fnvtool.exe";
#[cfg(not(windows))]
const FNVTOOL_EXE: &str = "fnvtool";

const MAX_MISSING_NAMES: usize = 8;
static TEMP_SCAN_SEQ: AtomicU64 = AtomicU64::new(1);

/// Locates the sibling `fnvtool` binary beside the launcher, beside the game binary, or in a
/// development checkout's target folders.
pub(crate) fn find_fnvtool(game_exe: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = std::env::current_exe().ok().as_deref().and_then(Path::parent) {
        let beside = dir.join(FNVTOOL_EXE);
        if beside.is_file() {
            return Some(beside);
        }
        if let Some(root) = dir.ancestors().find(|a| a.join("Cargo.toml").is_file() && a.join("crates").join("fnvtool").is_dir()) {
            for profile in ["release", "release-quick", "debug"] {
                let cand = root.join("target").join(profile).join(FNVTOOL_EXE);
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
    }
    if let Some(dir) = game_exe.and_then(Path::parent) {
        let beside = dir.join(FNVTOOL_EXE);
        if beside.is_file() {
            return Some(beside);
        }
    }
    None
}

/// Locates `schemas/fnv` beside `fnvtool`, beside `game_exe`, or in a parent checkout folder.
pub(crate) fn find_fnv_schema(fnvtool: &Path, game_exe: Option<&Path>) -> Option<PathBuf> {
    for base in [fnvtool.parent(), game_exe.and_then(Path::parent)].into_iter().flatten() {
        for anc in base.ancestors().take(5) {
            let cand = anc.join("schemas").join("fnv");
            if cand.is_dir() {
                return Some(cand);
            }
        }
    }
    None
}

/// Optional offline compatibility catalog loaded from a local `compat-index.json`
/// (`nvforever.modcompat.catalog/1`, e.g. from `NVForever-ModCompat`). Never fetched over
/// the network implicitly; when absent, every row relies purely on local inspection.
#[derive(Debug, Default, Clone)]
pub(crate) struct CompatCatalog {
    by_nexus_id: HashMap<u64, CatalogHint>,
    by_plugin: HashMap<String, CatalogHint>,
    by_id: HashMap<String, CatalogHint>,
}

#[derive(Deserialize)]
struct CatalogFile {
    #[serde(default)]
    mods: Vec<CatalogMod>,
}

#[derive(Deserialize)]
struct CatalogMod {
    id: String,
    #[serde(default)]
    nexus_id: Option<u64>,
    #[serde(default)]
    required_plugins: Vec<String>,
    #[serde(default)]
    status: String,
    #[serde(default)]
    check_depth: String,
    #[serde(default)]
    tested_nvf_commit: Option<String>,
    #[serde(default)]
    notes: String,
}

impl CompatCatalog {
    /// Loads `compat-index.json` from `NVF_MODCOMPAT_INDEX`, `<home>/compat-index.json`, or
    /// beside the launcher binary when present. Returns an empty catalog if none is found.
    pub(crate) fn load_optional(home_root: Option<&Path>) -> Self {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Ok(env_path) = std::env::var("NVF_MODCOMPAT_INDEX") {
            let trimmed = env_path.trim();
            if !trimmed.is_empty() {
                candidates.push(PathBuf::from(trimmed));
            }
        }
        if let Some(root) = home_root {
            candidates.push(root.join("compat-index.json"));
        }
        if let Some(dir) = std::env::current_exe().ok().as_deref().and_then(Path::parent) {
            candidates.push(dir.join("compat-index.json"));
        }
        for path in candidates {
            if let Ok(bytes) = std::fs::read(&path) {
                if let Ok(cat) = Self::parse_json(&bytes) {
                    return cat;
                }
            }
        }
        Self::default()
    }

    pub(crate) fn parse_json(bytes: &[u8]) -> Result<Self, String> {
        let file: CatalogFile =
            serde_json::from_slice(bytes).map_err(|e| format!("invalid compat-index.json: {e}"))?;
        let mut out = Self::default();
        for m in file.mods {
            let hint = CatalogHint {
                status: m.status,
                check_depth: m.check_depth,
                tested_commit: m.tested_nvf_commit,
                notes: m.notes,
            };
            if let Some(nid) = m.nexus_id {
                out.by_nexus_id.insert(nid, hint.clone());
            }
            for plug in m.required_plugins {
                out.by_plugin.insert(plug.to_ascii_lowercase(), hint.clone());
            }
            out.by_id.insert(m.id.to_ascii_lowercase(), hint);
        }
        Ok(out)
    }

    pub(crate) fn lookup(&self, folder_name: &str, mod_plugins: &[String]) -> Option<&CatalogHint> {
        if self.by_id.is_empty() {
            return None;
        }
        if let Some(hit) = extract_nexus_id(folder_name).and_then(|nid| self.by_nexus_id.get(&nid)) {
            return Some(hit);
        }
        for plug in mod_plugins {
            if let Some(hit) = self.by_plugin.get(&plug.to_ascii_lowercase()) {
                return Some(hit);
            }
        }
        let norm: String = folder_name
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        self.by_id.get(norm.trim_matches('_'))
    }
}

/// Extracts a Nexus mod ID from common Vortex/Nexus archive folder naming
/// (`Mod Name-66666-4-4-1712345678` or `Mod Name 66666 4.4 ...`).
pub(crate) fn extract_nexus_id(folder_name: &str) -> Option<u64> {
    let bytes = folder_name.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'-' || bytes[i] == b' ' {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            let digits = end - start;
            if (4..=6).contains(&digits) && (end == bytes.len() || bytes[end] == b'-' || bytes[end] == b' ') {
                if let Ok(val) = folder_name[start..end].parse::<u64>() {
                    // Skip calendar years (1990..=2099) that could appear as 4-digit tokens.
                    if !(1990..=2099).contains(&val) {
                        return Some(val);
                    }
                }
            }
        }
    }
    None
}

#[derive(Deserialize)]
struct ConnectionsReport {
    #[serde(default)]
    plugins: Vec<ConnectionsPlugin>,
}

#[derive(Deserialize)]
struct ConnectionsPlugin {
    plugin: String,
    #[serde(default)]
    units: usize,
    #[serde(default)]
    units_kept_bytes: usize,
    #[serde(default)]
    functions: Vec<ConnectionsFunction>,
}

#[derive(Deserialize)]
struct ConnectionsFunction {
    name: String,
    status: String,
}

/// Parses `fnv.ext.connections/1` JSON stdout from `fnvtool ext connections` into per-plugin
/// script scan summaries (keyed by lowercase plugin filename).
pub(crate) fn parse_connections_json(bytes: &[u8]) -> Result<HashMap<String, ScriptScanRow>, String> {
    let report: ConnectionsReport =
        serde_json::from_slice(bytes).map_err(|e| format!("could not parse fnvtool ext connections JSON: {e}"))?;
    let mut out = HashMap::with_capacity(report.plugins.len());
    for plug in report.plugins {
        let mut row = ScriptScanRow {
            units: plug.units,
            compile_errors: plug.units_kept_bytes,
            ..Default::default()
        };
        let mut missing: BTreeSet<String> = BTreeSet::new();
        for f in plug.functions {
            match f.status.as_str() {
                "unknown" => {
                    row.unknown_functions += 1;
                    if missing.len() < MAX_MISSING_NAMES {
                        missing.insert(f.name);
                    }
                }
                "unhandled" => {
                    row.unhandled_calls += 1;
                    if missing.len() < MAX_MISSING_NAMES {
                        missing.insert(f.name);
                    }
                }
                "stub" => {
                    row.stub_calls += 1;
                    if missing.len() < MAX_MISSING_NAMES {
                        missing.insert(format!("{} (stub)", f.name));
                    }
                }
                _ => {}
            }
        }
        row.missing_names = missing.into_iter().collect();
        out.insert(plug.plugin.to_ascii_lowercase(), row);
    }
    Ok(out)
}

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Formats active plugin paths into a load-order `.txt` file accepted by `fnvtool` (#8446),
/// avoiding Windows' 32,767-character command-line limit (`os error 206`) on large mod lists.
pub(crate) fn format_load_order_file(plugin_paths: &[PathBuf]) -> String {
    let mut out = String::new();
    for p in plugin_paths {
        out.push_str(&p.to_string_lossy());
        out.push('\n');
    }
    out
}

/// Vanilla FNV / FO3 / DLC base masters skipped from `--plugin` selection during mod script
/// checks (still loaded in the load-order file for FormID/master resolution, but excluded from
/// the `connections` unit budget so large 255-plugin / TTW load orders never hit `MAX_UNITS`).
const BASE_GAME_MASTERS: &[&str] = &[
    "falloutnv.esm",
    "deadmoney.esm",
    "honesthearts.esm",
    "oldworldblues.esm",
    "lonesomeroad.esm",
    "gunrunnersarsenal.esm",
    "caravanpack.esm",
    "classicpack.esm",
    "mercenarypack.esm",
    "tribalpack.esm",
    "fallout3.esm",
    "anchorage.esm",
    "thepitt.esm",
    "brokensteel.esm",
    "pointlookout.esm",
    "zeta.esm",
];

pub(crate) fn is_base_game_master(plugin_name: &str) -> bool {
    BASE_GAME_MASTERS.iter().any(|b| b.eq_ignore_ascii_case(plugin_name))
}

fn run_script_scan_batch(
    fnvtool: &Path,
    schema_fnv: &Path,
    data_dir: &Path,
    list_path: &Path,
    selected_plugins: &[String],
) -> Result<HashMap<String, ScriptScanRow>, String> {
    let mut cmd = Command::new(fnvtool);
    cmd.args(["ext", "connections"])
        .arg(data_dir)
        .arg(list_path)
        .arg("--schema")
        .arg(schema_fnv);
    for name in selected_plugins {
        cmd.arg("--plugin").arg(name);
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd.output().map_err(|e| format!("failed to run {}: {e}", fnvtool.display()))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
        // If a massive load order still exceeds `connections`'s internal unit or call-site cap,
        // bisect the selected mod plugins and merge the reports cleanly.
        if selected_plugins.len() > 1 && err.contains("limit exceeded") {
            let mid = selected_plugins.len() / 2;
            let mut merged = run_script_scan_batch(fnvtool, schema_fnv, data_dir, list_path, &selected_plugins[..mid])?;
            let right = run_script_scan_batch(fnvtool, schema_fnv, data_dir, list_path, &selected_plugins[mid..])?;
            merged.extend(right);
            return Ok(merged);
        }
        let detail = if err.is_empty() { format!("exit code {:?}", output.status.code()) } else { err };
        return Err(format!("fnvtool ext connections failed: {detail}"));
    }
    parse_connections_json(&output.stdout)
}

/// Exclusively creates a unique temporary load-order `.txt` file (via `create_new(true)`),
/// installing its [`TempFileGuard`] immediately before writing so partial writes never leak.
fn create_temp_load_order_file(plugin_paths: &[PathBuf]) -> Result<(PathBuf, TempFileGuard), String> {
    use std::io::Write;
    let dir = std::env::temp_dir();
    let pid = std::process::id();
    let list_text = format_load_order_file(plugin_paths);
    for _ in 0..1024 {
        let seq = TEMP_SCAN_SEQ.fetch_add(1, Ordering::Relaxed);
        let cand = dir.join(format!("nvf-script-scan-{pid}-{seq}.txt"));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&cand) {
            Ok(mut file) => {
                // Install cleanup guard BEFORE writing so any write error still deletes the file.
                let guard = TempFileGuard(cand.clone());
                file.write_all(list_text.as_bytes())
                    .map_err(|e| format!("failed to write temporary plugin list {}: {e}", cand.display()))?;
                file.flush()
                    .map_err(|e| format!("failed to flush temporary plugin list {}: {e}", cand.display()))?;
                return Ok((cand, guard));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("failed to create temporary plugin list {}: {e}", cand.display())),
        }
    }
    Err("could not allocate a unique temporary plugin list file".into())
}

/// Runs `fnvtool ext connections` over the active plugin paths (via an exclusively created
/// temporary load-order `.txt` file so 255+ full paths never overflow the OS command-line limit),
/// selecting only non-base-game mod plugins and automatically bisecting if a giant modlist hits
/// the unit cap.
pub(crate) fn run_script_scan(
    fnvtool: &Path,
    schema_fnv: &Path,
    data_dir: &Path,
    plugin_paths: &[PathBuf],
) -> Result<HashMap<String, ScriptScanRow>, String> {
    if plugin_paths.is_empty() {
        return Err("no active plugins to scan".into());
    }
    let (list_path, _guard) = create_temp_load_order_file(plugin_paths)?;

    let mod_plugins: Vec<String> = plugin_paths
        .iter()
        .filter_map(|p| p.file_name().and_then(|n| n.to_str()))
        .filter(|name| !is_base_game_master(name))
        .map(ToOwned::to_owned)
        .collect();
    if mod_plugins.is_empty() {
        return Ok(HashMap::new());
    }
    // Keep each invocation's `--plugin` arguments well below OS command-line limits (~60/batch).
    let mut merged = HashMap::new();
    for chunk in mod_plugins.chunks(60) {
        let part = run_script_scan_batch(fnvtool, schema_fnv, data_dir, &list_path, chunk)?;
        merged.extend(part);
    }
    Ok(merged)
}

/// Aggregates per-plugin `fnvtool ext connections` summaries for all plugins belonging to a mod.
pub(crate) fn aggregate_mod_scripts(
    mod_plugins: &[String],
    per_plugin: &HashMap<String, ScriptScanRow>,
) -> Option<ScriptScanRow> {
    let mut found_any = false;
    let mut total = ScriptScanRow::default();
    let mut names: BTreeSet<String> = BTreeSet::new();
    for plug in mod_plugins {
        let Some(row) = per_plugin.get(&plug.to_ascii_lowercase()) else {
            continue;
        };
        found_any = true;
        total.units += row.units;
        total.compile_errors += row.compile_errors;
        total.unknown_functions += row.unknown_functions;
        total.unhandled_calls += row.unhandled_calls;
        total.stub_calls += row.stub_calls;
        for name in &row.missing_names {
            if names.len() < MAX_MISSING_NAMES {
                names.insert(name.clone());
            }
        }
    }
    if !found_any {
        return None;
    }
    total.missing_names = names.into_iter().collect();
    Some(total)
}

/// Per-row mod folder inputs for [`assess_row`].
pub(crate) struct RowInputs<'a> {
    pub folder_name: &'a str,
    pub row_on: bool,
    pub files: &'a [String],
    pub top_level: &'a [String],
    pub mod_plugins: &'a [String],
}

/// Computes the offline compatibility assessment for one mod folder row.
pub(crate) fn assess_row(
    row: RowInputs<'_>,
    active_overlaps: &[mod_overlap::Found],
    per_plugin_scripts: &HashMap<String, ScriptScanRow>,
    catalog: &CompatCatalog,
) -> ModAssessment {
    let row_overlaps: Vec<mod_overlap::Found> = if row.row_on {
        active_overlaps
            .iter()
            .filter(|found| {
                let norm = mod_overlap::normalize_data_path(&found.file);
                row.mod_plugins.iter().any(|p| p.eq_ignore_ascii_case(&found.file))
                    || row.files.iter().any(|f| mod_overlap::normalize_data_path(f) == norm)
            })
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    let script_scan = aggregate_mod_scripts(row.mod_plugins, per_plugin_scripts);
    let hint = catalog.lookup(row.folder_name, row.mod_plugins);
    mod_runtime::assess_mod_with_catalog(row.files, row.top_level, &row_overlaps, script_scan.as_ref(), hint)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_settings_layout::mod_runtime::CompatStatus;

    #[test]
    fn parses_fnv_ext_connections_json_into_per_plugin_rows() {
        let sample = br#"{
            "schema": "fnv.ext.connections/1",
            "plugins": [
                {
                    "plugin": "SyntheticMod.esp",
                    "units": 7,
                    "units_kept_bytes": 1,
                    "functions": [
                        { "name": "GetNVSEVersion", "status": "registered" },
                        { "name": "UnbuiltFuncA", "status": "unknown" },
                        { "name": "UnhandledFuncB", "status": "unhandled" },
                        { "name": "StubFuncC", "status": "stub" }
                    ]
                }
            ]
        }"#;
        let parsed = parse_connections_json(sample).unwrap();
        let row = parsed.get("syntheticmod.esp").expect("lowercase key");
        assert_eq!(row.units, 7);
        assert_eq!(row.compile_errors, 1);
        assert_eq!(row.unknown_functions, 1);
        assert_eq!(row.unhandled_calls, 1);
        assert_eq!(row.stub_calls, 1);
        assert_eq!(row.blocker_count(), 3);
        assert!(row.missing_names.iter().any(|n| n == "UnbuiltFuncA"));
        assert!(row.missing_names.iter().any(|n| n == "UnhandledFuncB"));
        assert!(row.missing_names.iter().any(|n| n == "StubFuncC (stub)"));
    }

    #[test]
    fn extracts_nexus_id_and_matches_optional_catalog() {
        assert_eq!(extract_nexus_id("Just Assorted Mods-66666-4-4-1712345678"), Some(66666));
        assert_eq!(extract_nexus_id("JohnnyGuitar NVSE 66927 5.28 2026-05-30T08-10Z"), Some(66927));
        assert_eq!(extract_nexus_id("PlainFolderName"), None);

        let sample = br#"{
            "schema": "nvforever.modcompat.catalog/1",
            "mods": [
                {
                    "id": "synth_verified",
                    "nexus_id": 66666,
                    "required_plugins": ["SynthVerified.esp"],
                    "status": "verified_live",
                    "check_depth": "save_reload",
                    "tested_nvf_commit": "abc123456789",
                    "notes": "Verified clean"
                }
            ]
        }"#;
        let cat = CompatCatalog::parse_json(sample).unwrap();
        let hit = cat.lookup("Synthetic Pack-66666-1-0", &[]).expect("nexus match");
        assert_eq!(hit.status, "verified_live");
        let by_plug = cat.lookup("RenamedFolder", &["synthverified.esp".into()]).expect("plugin match");
        assert_eq!(by_plug.check_depth, "save_reload");
    }

    #[test]
    fn aggregates_multiple_plugins_and_assesses_row_overlaps_only_when_enabled() {
        let mut per_plugin = HashMap::new();
        per_plugin.insert(
            "a.esp".to_string(),
            ScriptScanRow { units: 2, compile_errors: 0, unknown_functions: 1, unhandled_calls: 0, stub_calls: 0, missing_names: vec!["Foo".into()] },
        );
        per_plugin.insert(
            "b.esp".to_string(),
            ScriptScanRow { units: 3, compile_errors: 1, unknown_functions: 0, unhandled_calls: 0, stub_calls: 0, missing_names: vec![] },
        );
        let agg = aggregate_mod_scripts(&["A.esp".into(), "B.esp".into()], &per_plugin).unwrap();
        assert_eq!(agg.units, 5);
        assert_eq!(agg.blocker_count(), 2);

        let empty_cat = CompatCatalog::default();
        let ov = mod_overlap::find(["JustAssortedMods.esp"], |k| k == "quick-loot");
        let jam_files = ["JustAssortedMods.esp".into()];
        let jam_plugs = ["justassortedmods.esp".into()];
        let when_on = assess_row(
            RowInputs { folder_name: "JAM", row_on: true, files: &jam_files, top_level: &[], mod_plugins: &jam_plugs },
            &ov,
            &HashMap::new(),
            &empty_cat,
        );
        assert_eq!(when_on.status, CompatStatus::Overlaps);
        let when_off = assess_row(
            RowInputs { folder_name: "JAM", row_on: false, files: &jam_files, top_level: &[], mod_plugins: &jam_plugs },
            &ov,
            &HashMap::new(),
            &empty_cat,
        );
        assert_eq!(when_off.status, CompatStatus::Untested);
        assert!(is_base_game_master("FalloutNV.esm"));
        assert!(is_base_game_master("Fallout3.esm"));
        assert!(!is_base_game_master("JustAssortedMods.esp"));
    }

    #[test]
    fn formats_load_order_text_file_with_one_path_per_line() {
        let txt = format_load_order_file(&[PathBuf::from("FalloutNV.esm"), PathBuf::from("Mods/A.esp")]);
        assert_eq!(txt, "FalloutNV.esm\nMods/A.esp\n");
    }

    #[test]
    fn temp_load_order_file_is_exclusive_and_cleaned_up_on_drop() {
        let (path, guard) = create_temp_load_order_file(&[PathBuf::from("FalloutNV.esm")]).unwrap();
        assert!(path.is_file());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "FalloutNV.esm\n");
        drop(guard);
        assert!(!path.exists(), "TempFileGuard must delete temp file on drop");
    }
}
