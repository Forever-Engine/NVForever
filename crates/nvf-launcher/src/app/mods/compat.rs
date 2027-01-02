//! Offline mod compatibility assessment, cancellable whole/single-mod `fnvtool ext connections`
//! script scanning, and sanitized report formatting (`docs/spec-notes/mod-compat-runtime.md`,
//! `#6923`, `#7235`; co-authored with `@jojokengly`, `#10194`).
//!

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use nvf_settings_layout::mod_overlap;
use nvf_settings_layout::mod_runtime::{self, CompatStatus, ModAssessment, ScriptScanRow};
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

fn select_scan_plugins(plugin_paths: &[PathBuf], only_plugins: Option<&HashSet<String>>) -> Vec<String> {
    plugin_paths
        .iter()
        .filter_map(|p| p.file_name().and_then(|n| n.to_str()))
        .filter(|name| {
            !is_base_game_master(name)
                && only_plugins.is_none_or(|set| set.contains(&name.to_ascii_lowercase()))
        })
        .map(ToOwned::to_owned)
        .collect()
}

fn run_script_scan_batch(
    fnvtool: &Path,
    schema_fnv: &Path,
    data_dir: &Path,
    list_path: &Path,
    selected_plugins: &[String],
    cancel: &AtomicBool,
) -> Result<HashMap<String, ScriptScanRow>, String> {
    if cancel.load(Ordering::Relaxed) {
        return Ok(HashMap::new());
    }
    let mut cmd = Command::new(fnvtool);
    cmd.args(["ext", "connections"])
        .arg(data_dir)
        .arg(list_path)
        .arg("--schema")
        .arg(schema_fnv);
    for name in selected_plugins {
        cmd.arg(format!("--plugin={name}"));
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| format!("failed to run {}: {e}", fnvtool.display()))?;
    // Drain stdout and stderr on helper threads so large JSON output cannot fill the OS pipe
    // buffer and deadlock while we poll `try_wait()` for cancellation.
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_reader = std::thread::spawn(move || {
        use std::io::Read;
        let mut buf = Vec::new();
        if let Some(mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let stderr_reader = std::thread::spawn(move || {
        use std::io::Read;
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stdout_reader.join();
            let _ = stderr_reader.join();
            return Ok(HashMap::new());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(25)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err(format!("failed waiting for {}: {e}", fnvtool.display()));
            }
        }
    };
    let stdout = stdout_reader.join().unwrap_or_default();
    let stderr = stderr_reader.join().unwrap_or_default();
    if !status.success() {
        let err = String::from_utf8_lossy(&stderr).trim().to_string();
        if selected_plugins.len() > 1 && err.contains("limit exceeded") {
            let mid = selected_plugins.len() / 2;
            let mut merged = run_script_scan_batch(fnvtool, schema_fnv, data_dir, list_path, &selected_plugins[..mid], cancel)?;
            if !cancel.load(Ordering::Relaxed) {
                let right = run_script_scan_batch(fnvtool, schema_fnv, data_dir, list_path, &selected_plugins[mid..], cancel)?;
                merged.extend(right);
            }
            return Ok(merged);
        }
        let detail = if err.is_empty() { format!("exit code {:?}", status.code()) } else { err };
        return Err(format!("fnvtool ext connections failed: {detail}"));
    }
    parse_connections_json(&stdout)
}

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

/// Outcome of a cancellable `fnvtool ext connections` script scan.
pub(crate) struct ScriptScanOutcome {
    pub results: HashMap<String, ScriptScanRow>,
    pub cancelled: bool,
}

/// Runs `fnvtool ext connections` over active `plugin_paths` (writing the full load order to an
/// exclusively created temp `.txt` file so masters resolve cleanly without overflowing OS argv
/// limits), scanning either all non-base-game plugins or only those in `only_plugins`.
pub(crate) fn run_script_scan(
    fnvtool: &Path,
    schema_fnv: &Path,
    data_dir: &Path,
    plugin_paths: &[PathBuf],
    only_plugins: Option<&HashSet<String>>,
    cancel: &AtomicBool,
    progress: Option<&crate::app::scan::ScanProgress>,
) -> Result<ScriptScanOutcome, String> {
    if plugin_paths.is_empty() {
        return Err("no active plugins to scan".into());
    }
    let mod_plugins = select_scan_plugins(plugin_paths, only_plugins);
    if mod_plugins.is_empty() {
        return Ok(ScriptScanOutcome { results: HashMap::new(), cancelled: false });
    }
    let (list_path, _guard) = create_temp_load_order_file(plugin_paths)?;
    if let Some(p) = progress {
        p.total.store(mod_plugins.len(), Ordering::Relaxed);
        p.done.store(0, Ordering::Relaxed);
        p.set_phase("Checking mod scripts…");
    }

    let mut merged = HashMap::new();
    let mut done = 0usize;
    for chunk in mod_plugins.chunks(60) {
        if cancel.load(Ordering::Relaxed) {
            return Ok(ScriptScanOutcome { results: merged, cancelled: true });
        }
        if let Some(p) = progress {
            p.set_current(chunk.first().map(String::as_str).unwrap_or(""));
        }
        let part = run_script_scan_batch(fnvtool, schema_fnv, data_dir, &list_path, chunk, cancel)?;
        merged.extend(part);
        done += chunk.len();
        if let Some(p) = progress {
            p.done.store(done, Ordering::Relaxed);
        }
    }
    let cancelled = cancel.load(Ordering::Relaxed);
    Ok(ScriptScanOutcome { results: merged, cancelled })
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
    mod_runtime::assess_mod(row.files, row.top_level, &row_overlaps, script_scan.as_ref())
}

pub(super) const STATUS_PILLS: [(CompatStatus, &str); 10] = [
    (CompatStatus::OutOfScope, "Out of scope"),
    (CompatStatus::ScriptIssues, "Script issues"),
    (CompatStatus::Partial, "Partial"),
    (CompatStatus::Overlaps, "Overlaps"),
    (CompatStatus::BuiltIn, "Built-in"),
    (CompatStatus::Emulated, "Emulated"),
    (CompatStatus::LoadsOnly, "Loads only"),
    (CompatStatus::StaticScanned, "Static scanned"),
    (CompatStatus::Verified, "Verified"),
    (CompatStatus::Untested, "Untested"),
];

pub(super) fn status_counts(statuses: impl Iterator<Item = CompatStatus>) -> [usize; STATUS_PILLS.len()] {
    let mut counts = [0; STATUS_PILLS.len()];
    for status in statuses {
        counts[status.severity_rank() as usize] += 1;
    }
    counts
}

#[test]
fn summary_counts_each_status_separately() {
    let counts = status_counts(STATUS_PILLS.iter().map(|&(status, _)| status));
    assert_eq!(counts, [1; STATUS_PILLS.len()]);
}

/// Replaces control characters (including `\r`, `\n`, `\0`) with spaces and trims the field so
/// report lines cannot be injected or broken by unusual mod names or messages.
fn sanitize_report_field(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().to_string()
}

/// Formats a sanitized plain-text/Markdown compatibility summary for `Copy report` (zero personal
/// filesystem paths or game content).
pub(crate) fn format_compat_report(entries: &[(String, &ModAssessment)]) -> String {
    let counts = status_counts(entries.iter().map(|(_, a)| a.status));
    let mut out = String::from("# NVForever Mod Compatibility Summary\n\n");
    for (status, label) in STATUS_PILLS {
        out.push_str(&format!("- {label}: {}\n", counts[status.severity_rank() as usize]));
    }
    let mut sorted: Vec<&(String, &ModAssessment)> = entries.iter().filter(|(_, a)| a.status.is_issue()).collect();
    sorted.sort_by(|a, b| a.1.status.severity_rank().cmp(&b.1.status.severity_rank()).then_with(|| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase())));
    if !sorted.is_empty() {
        out.push_str("\n## Issues & Overlaps\n\n");
        for (name, a) in sorted {
            out.push_str(&format!(
                "- **{}** [{}]: {}\n",
                sanitize_report_field(name),
                sanitize_report_field(&a.badge),
                sanitize_report_field(&a.summary),
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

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

        let ov = mod_overlap::find(["JustAssortedMods.esp"], |k| k == "quick-loot");
        let jam_files = ["JustAssortedMods.esp".into()];
        let jam_plugs = ["justassortedmods.esp".into()];
        let when_on = assess_row(RowInputs { row_on: true, files: &jam_files, top_level: &[], mod_plugins: &jam_plugs }, &ov, &HashMap::new());
        assert_eq!(when_on.status, CompatStatus::Overlaps);
        let when_off = assess_row(RowInputs { row_on: false, files: &jam_files, top_level: &[], mod_plugins: &jam_plugs }, &ov, &HashMap::new());
        assert_eq!(when_off.status, CompatStatus::Untested);
        assert!(is_base_game_master("FalloutNV.esm"));
        assert!(!is_base_game_master("JustAssortedMods.esp"));
    }

    #[test]
    fn only_plugins_scopes_scan_selection_and_cancel_returns_early() {
        let paths = vec![
            PathBuf::from("FalloutNV.esm"),
            PathBuf::from("Alpha.esp"),
            PathBuf::from("Beta.esp"),
        ];
        let only: HashSet<String> = ["beta.esp".to_string()].into_iter().collect();
        assert_eq!(select_scan_plugins(&paths, Some(&only)), vec!["Beta.esp"]);
        assert_eq!(select_scan_plugins(&paths, None), vec!["Alpha.esp", "Beta.esp"]);

        let cancel = AtomicBool::new(true);
        let outcome = run_script_scan(Path::new("nonexistent-fnvtool"), Path::new("schema"), Path::new("data"), &paths, None, &cancel, None).unwrap();
        assert!(outcome.cancelled);
        assert!(outcome.results.is_empty());
    }

    #[test]
    fn formats_load_order_text_file_and_temp_guard_cleans_up() {
        let txt = format_load_order_file(&[PathBuf::from("FalloutNV.esm"), PathBuf::from("Mods/A.esp")]);
        assert_eq!(txt, "FalloutNV.esm\nMods/A.esp\n");

        let (path, guard) = create_temp_load_order_file(&[PathBuf::from("FalloutNV.esm")]).unwrap();
        assert!(path.is_file());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "FalloutNV.esm\n");
        drop(guard);
        assert!(!path.exists(), "TempFileGuard must delete temp file on drop");
    }

    #[test]
    fn format_compat_report_summarizes_counts_and_lists_only_issues() {
        let bad = ModAssessment {
            status: CompatStatus::OutOfScope,
            badge: "Out of scope".into(),
            summary: "Unsupported injector `d3d9.dll`.".into(),
            details: Vec::new(),
            binaries: vec!["d3d9.dll".into()],
        };
        let ok = ModAssessment {
            status: CompatStatus::Verified,
            badge: "Verified".into(),
            summary: "Clean.".into(),
            details: Vec::new(),
            binaries: Vec::new(),
        };
        let report = format_compat_report(&[("GoodMod".into(), &ok), ("BadInjector".into(), &bad)]);
        assert!(report.contains("- Out of scope: 1"));
        assert!(report.contains("- Verified: 1"));
        assert!(report.contains("**BadInjector** [Out of scope]"));
        assert!(!report.contains("**GoodMod**"));
    }

    #[test]
    fn format_compat_report_strips_control_characters() {
        let bad = ModAssessment {
            status: CompatStatus::ScriptIssues,
            badge: "Missing\n(2)".into(),
            summary: "Bad\r\nline\0tail".into(),
            details: Vec::new(),
            binaries: Vec::new(),
        };
        let report = format_compat_report(&[("Evil\n- **Fake**".into(), &bad)]);
        assert!(!report.contains('\r'));
        assert!(!report.contains('\0'));
        let issue_lines: Vec<&str> = report.lines().filter(|l| l.starts_with("- **")).collect();
        assert_eq!(issue_lines.len(), 1, "report must not allow newline injection: {report:?}");
        assert!(issue_lines[0].contains("Missing (2)"));
        assert!(issue_lines[0].contains("Bad  line tail"));
    }
}
