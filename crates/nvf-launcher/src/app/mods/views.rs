//! Milestone 5a views over data the launcher already has (`#7235` Wave 6a):
//! - Separate Data tab: virtual merged file tree (loose files + Overwrite + opt-in off-thread BSA indexing)
//! - Problems list tab: aggregated missing masters, Overwrite files, missing mod folders,
//!   empty/no-game-files mods, feature overlaps, and compat warnings with jump actions
//! - Mod Information window: Files, Conflicts, Notes & Meta, Plugins, and Compat tabs

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use fnv_install::plugins;
use nvf_settings_layout::mod_runtime::{CompatStatus, ModAssessment};

use super::super::ModRow;

/// One merged virtual file entry in the Data tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct DataEntry {
    pub path: String,
    pub winner: String,
    pub from_bsa: bool,
    pub conflict_count: usize,
}

/// Builds the merged virtual file list for the Data tab.
///
/// Precedence (lowest to highest, matching Gamebryo VFS):
/// 1. Opt-in BSA archive entries (`bsa_entries`: `(archive_label, rel_path)`), in archive order
/// 2. Enabled non-separator mods' loose files in mod-list priority order
/// 3. `Overwrite` loose files (always highest priority)
pub(in crate::app) fn build_data_entries(
    rows: &[ModRow],
    folder_files: &HashMap<String, Vec<String>>,
    overwrite_files: &[(String, u64)],
    bsa_entries: &[(String, String)],
) -> Vec<DataEntry> {
    // key (lowercased forward-slash path) -> (display_path, winner, from_bsa, provider_count)
    let mut map: HashMap<String, (String, String, bool, usize)> = HashMap::new();

    for (archive_label, rel) in bsa_entries {
        let norm = rel.replace('\\', "/");
        let key = norm.to_ascii_lowercase();
        map.entry(key)
            .and_modify(|e| {
                e.1 = archive_label.clone();
                e.2 = true;
                e.3 += 1;
            })
            .or_insert_with(|| (norm, archive_label.clone(), true, 1));
    }

    for row in rows {
        if row.separator || !row.on {
            continue;
        }
        let Some(files) = folder_files.get(&row.name) else { continue };
        for rel in files {
            let norm = rel.replace('\\', "/");
            let key = norm.to_ascii_lowercase();
            map.entry(key)
                .and_modify(|e| {
                    e.1 = row.name.clone();
                    e.2 = false;
                    e.3 += 1;
                })
                .or_insert_with(|| (norm, row.name.clone(), false, 1));
        }
    }

    for (rel, _) in overwrite_files {
        let norm = rel.replace('\\', "/");
        let key = norm.to_ascii_lowercase();
        map.entry(key)
            .and_modify(|e| {
                e.1 = "Overwrite".to_string();
                e.2 = false;
                e.3 += 1;
            })
            .or_insert_with(|| (norm, "Overwrite".to_string(), false, 1));
    }

    let mut out: Vec<DataEntry> = map
        .into_values()
        .map(|(path, winner, from_bsa, count)| DataEntry {
            path,
            winner,
            from_bsa,
            conflict_count: count.saturating_sub(1),
        })
        .collect();
    out.sort_by_key(|a| a.path.to_ascii_lowercase());
    out
}

/// Filters `entries` by case-insensitive substring on path or winner, and optional conflicts-only flag.
pub(in crate::app) fn filter_data_entries(
    entries: &[DataEntry],
    query: &str,
    conflicts_only: bool,
) -> Vec<usize> {
    let q = query.trim().to_ascii_lowercase();
    entries
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            if conflicts_only && e.conflict_count == 0 {
                return false;
            }
            if q.is_empty() {
                return true;
            }
            e.path.to_ascii_lowercase().contains(&q) || e.winner.to_ascii_lowercase().contains(&q)
        })
        .map(|(i, _)| i)
        .collect()
}

/// Collects `(archive_label, full_path)` for `.bsa` archives in enabled mod folders and `Data/`.
pub(in crate::app) fn collect_bsa_paths(
    mods_dir: Option<&Path>,
    data_dir: Option<&Path>,
    rows: &[ModRow],
    folder_files: &HashMap<String, Vec<String>>,
) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    if let Some(data) = data_dir {
        if let Ok(rd) = std::fs::read_dir(data) {
            let mut names: Vec<(String, PathBuf)> = rd
                .flatten()
                .filter_map(|e| {
                    let p = e.path();
                    let name = e.file_name().to_string_lossy().into_owned();
                    if name.to_ascii_lowercase().ends_with(".bsa") && p.is_file() {
                        Some((name, p))
                    } else {
                        None
                    }
                })
                .collect();
            names.sort_by_key(|(n, _)| n.to_ascii_lowercase());
            for (name, path) in names {
                if seen.insert(name.to_ascii_lowercase()) {
                    out.push((format!("BSA: {name}"), path));
                }
            }
        }
    }
    if let Some(mods_root) = mods_dir {
        for row in rows {
            if row.separator || !row.on {
                continue;
            }
            let Some(files) = folder_files.get(&row.name) else { continue };
            let mod_dir = fnv_install::child_ci(mods_root, &row.name).unwrap_or_else(|| mods_root.join(&row.name));
            for rel in files {
                if rel.to_ascii_lowercase().ends_with(".bsa") {
                    let direct = mod_dir.join(rel);
                    let under_data = mod_dir.join("Data").join(rel);
                    let path = if direct.is_file() { direct } else if under_data.is_file() { under_data } else { continue };
                    let leaf = path.file_name().and_then(|n| n.to_str()).unwrap_or(rel);
                    out.push((format!("BSA: {} ({leaf})", row.name), path));
                }
            }
        }
    }
    out
}

/// Indexes `.bsa` directory listings off-thread using `fnv_bsa::Archive::open`, checking `cancel`
/// between archives and skipping unreadable archives gracefully.
pub(in crate::app) fn index_bsa_entries(
    bsas: &[(String, PathBuf)],
    cancel: &Arc<AtomicBool>,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (label, path) in bsas {
        if cancel.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let Ok(archive) = fnv_bsa::Archive::open(path) else {
            continue;
        };
        if !archive.names_present() {
            continue;
        }
        for entry in archive.entries() {
            let p = entry.path();
            if !p.is_empty() {
                out.push((label.clone(), p));
            }
        }
    }
    out
}

/// Background job handle for opt-in BSA indexing in the Data tab.
pub(in crate::app) struct BsaIndexJob {
    pub cancel: Arc<AtomicBool>,
    pub rx: std::sync::mpsc::Receiver<Vec<(String, String)>>,
    pub gen: u64,
}

impl BsaIndexJob {
    pub(in crate::app) fn spawn(bsas: Vec<(String, PathBuf)>, gen: u64) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = Arc::clone(&cancel);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let entries = index_bsa_entries(&bsas, &cancel_bg);
            if !cancel_bg.load(Ordering::Relaxed) {
                let _ = tx.send(entries);
            }
        });
        Self { cancel, rx, gen }
    }
}

/// Severity level for an entry in the Problems tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::app) enum ProblemSeverity {
    Error,
    Warning,
    Info,
}

/// Jump target when clicking a Problem item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) enum ProblemAction {
    JumpToMod(String),
    JumpToPlugin(String),
    OpenOverwrite,
    OpenCompat,
}

/// One aggregated diagnostic item in the Problems tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct ProblemItem {
    pub severity: ProblemSeverity,
    pub title: String,
    pub detail: String,
    pub action: ProblemAction,
}

/// Human-readable label for a [`CompatStatus`].
pub(in crate::app) fn compat_status_label(status: CompatStatus) -> &'static str {
    match status {
        CompatStatus::BuiltIn => "Built-in",
        CompatStatus::Emulated => "Emulated",
        CompatStatus::Overlaps => "Overlaps",
        CompatStatus::Partial => "Partial",
        CompatStatus::OutOfScope => "Out of scope",
        CompatStatus::ScriptIssues => "Script issues",
        CompatStatus::LoadsOnly => "Loads only",
        CompatStatus::StaticScanned => "Static scanned",
        CompatStatus::Verified => "Verified",
        CompatStatus::Untested => "Untested",
    }
}

/// Aggregates actionable problems from state the launcher already has in memory.
#[allow(clippy::too_many_arguments)]
pub(in crate::app) fn collect_problems(
    rows: &[ModRow],
    plugin_entries: &[plugins::PluginEntry],
    master_checks: &HashMap<String, crate::modlist::MasterCheck>,
    mod_missing: &HashSet<String>,
    folder_warnings: &HashMap<String, &'static str>,
    overwrite_count: usize,
    overlap_lines: &[String],
    mod_compat: &HashMap<String, ModAssessment>,
) -> Vec<ProblemItem> {
    let mut out = Vec::new();

    // 1. Missing or out-of-order masters on active plugins.
    for entry in plugin_entries {
        if !entry.active {
            continue;
        }
        let key = entry.name.to_ascii_lowercase();
        if let Some(crate::modlist::MasterCheck::Problems(problems)) = master_checks.get(&key) {
            let summary = problems.iter().map(|p| p.line()).collect::<Vec<_>>().join("; ");
            out.push(ProblemItem {
                severity: ProblemSeverity::Error,
                title: format!("Master problem: {}", entry.name),
                detail: summary,
                action: ProblemAction::JumpToPlugin(key),
            });
        }
    }

    // 2. Missing mod folders on enabled rows.
    for row in rows {
        if row.separator || !row.on {
            continue;
        }
        let key = row.name.to_ascii_lowercase();
        if mod_missing.contains(&key) {
            out.push(ProblemItem {
                severity: ProblemSeverity::Error,
                title: format!("Missing mod folder: {}", row.name),
                detail: "Enabled in the mod list, but its folder is not present in mods/.".into(),
                action: ProblemAction::JumpToMod(row.name.clone()),
            });
        }
    }

    // 3. Files in Overwrite.
    if overwrite_count > 0 {
        out.push(ProblemItem {
            severity: ProblemSeverity::Warning,
            title: format!("Files in Overwrite ({overwrite_count})"),
            detail: "Move generated files into a dedicated mod so Overwrite stays clean.".into(),
            action: ProblemAction::OpenOverwrite,
        });
    }

    // 4. Empty or no-game-files warnings on enabled mods.
    for row in rows {
        if row.separator || !row.on {
            continue;
        }
        if let Some(&warn) = folder_warnings.get(&row.name) {
            if !warn.is_empty() {
                let detail = match warn {
                    "empty" => "Folder is empty.",
                    "no-game-files" => "No recognized Fallout: New Vegas game files at top level.",
                    other => other,
                };
                out.push(ProblemItem {
                    severity: ProblemSeverity::Warning,
                    title: format!("Mod layout warning: {}", row.name),
                    detail: detail.into(),
                    action: ProblemAction::JumpToMod(row.name.clone()),
                });
            }
        }
    }

    // 5. NVForever built-in feature overlaps.
    for line in overlap_lines {
        out.push(ProblemItem {
            severity: ProblemSeverity::Warning,
            title: "Built-in feature overlap".into(),
            detail: line.clone(),
            action: ProblemAction::OpenCompat,
        });
    }

    // 6. Enabled mods with OutOfScope or Partial compatibility assessments.
    for row in rows {
        if row.separator || !row.on {
            continue;
        }
        if let Some(a) = mod_compat.get(&row.name) {
            let sev = match a.status {
                CompatStatus::OutOfScope | CompatStatus::ScriptIssues => Some(ProblemSeverity::Warning),
                CompatStatus::Partial => Some(ProblemSeverity::Info),
                _ => None,
            };
            if let Some(severity) = sev {
                out.push(ProblemItem {
                    severity,
                    title: format!("Compat ({}): {}", compat_status_label(a.status), row.name),
                    detail: a.summary.clone(),
                    action: ProblemAction::OpenCompat,
                });
            }
        }
    }

    out.sort_by(|a, b| a.severity.cmp(&b.severity).then_with(|| a.title.cmp(&b.title)));
    out
}

/// Active tab inside the Mod Information window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum ModInfoTab {
    #[default]
    Files,
    Conflicts,
    NotesMeta,
    Plugins,
    Compat,
}

/// State for the non-blocking Mod Information window (`#7235` M5).
#[derive(Clone, Debug)]
pub(in crate::app) struct ModInfoState {
    pub mod_name: String,
    pub tab: ModInfoTab,
    pub file_filter: String,
    pub note_draft: String,
    pub meta_lines: Vec<(String, String)>,
}

/// Bounded read of `[General]` key/value pairs from `<folder>/meta.ini` for display in Mod Info.
pub(in crate::app) fn read_meta_summary_pairs(folder: &Path) -> Vec<(String, String)> {
    let path = folder.join("meta.ini");
    let Ok(meta) = std::fs::metadata(&path) else {
        return Vec::new();
    };
    if !meta.is_file() || meta.len() > 256 * 1024 {
        return Vec::new();
    }
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let text = raw.strip_prefix('\u{FEFF}').unwrap_or(&raw);
    let mut in_general = false;
    let mut out = Vec::new();
    for line in text.lines() {
        let s = line.trim();
        if s.is_empty() || s.starts_with(';') || s.starts_with('#') {
            continue;
        }
        if let Some(rest) = s.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
            in_general = rest.trim().eq_ignore_ascii_case("General");
            continue;
        }
        if !in_general {
            continue;
        }
        if let Some((k, v)) = s.split_once('=') {
            let k = k.trim();
            let v = v.trim();
            if !k.is_empty() && !v.is_empty() {
                out.push((k.to_string(), v.to_string()));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mod_row(name: &str, on: bool) -> ModRow {
        ModRow::module(name.to_string(), on)
    }

    #[test]
    fn build_data_entries_applies_bsa_then_mod_priority_then_overwrite_precedence() {
        let rows = vec![
            mod_row("LowPrio", true),
            mod_row("DisabledMod", false),
            mod_row("HighPrio", true),
        ];
        let mut files = HashMap::new();
        files.insert(
            "LowPrio".to_string(),
            vec!["textures\\a.dds".to_string(), "meshes\\b.nif".to_string()],
        );
        files.insert("DisabledMod".to_string(), vec!["textures\\a.dds".to_string()]);
        files.insert("HighPrio".to_string(), vec!["textures\\a.dds".to_string()]);
        let overwrite = vec![("meshes/b.nif".to_string(), 128)];
        let bsas = vec![
            ("BSA: Fallout - Textures.bsa".to_string(), "textures/a.dds".to_string()),
            ("BSA: Fallout - Meshes.bsa".to_string(), "meshes/only_bsa.nif".to_string()),
        ];

        let entries = build_data_entries(&rows, &files, &overwrite, &bsas);
        let by_path: HashMap<&str, &DataEntry> = entries.iter().map(|e| (e.path.as_str(), e)).collect();

        // BSA < LowPrio < HighPrio (DisabledMod excluded) -> winner HighPrio, 2 conflicts
        let a = by_path["textures/a.dds"];
        assert_eq!(a.winner, "HighPrio");
        assert!(!a.from_bsa);
        assert_eq!(a.conflict_count, 2);

        // Overwrite beats LowPrio
        let b = by_path["meshes/b.nif"];
        assert_eq!(b.winner, "Overwrite");
        assert_eq!(b.conflict_count, 1);

        // BSA-only file preserved with from_bsa=true
        let c = by_path["meshes/only_bsa.nif"];
        assert!(c.from_bsa);
        assert_eq!(c.conflict_count, 0);

        // Filter conflicts-only
        let conflict_idxs = filter_data_entries(&entries, "", true);
        assert_eq!(conflict_idxs.len(), 2);
        let query_idxs = filter_data_entries(&entries, "highprio", false);
        assert_eq!(query_idxs.len(), 1);
    }

    #[test]
    fn collect_problems_aggregates_missing_folders_overwrite_warnings_overlaps_and_compat() {
        let rows = vec![mod_row("MissingMod", true), mod_row("EmptyMod", true), mod_row("OffMod", false)];
        let missing = HashSet::from(["missingmod".to_string(), "offmod".to_string()]);
        let warnings = HashMap::from([("EmptyMod".to_string(), "empty"), ("OffMod".to_string(), "empty")]);
        let overlaps = vec!["Quick Loot overlap".to_string()];

        let problems = collect_problems(&rows, &[], &HashMap::new(), &missing, &warnings, 3, &overlaps, &HashMap::new());
        assert_eq!(problems.len(), 4);
        assert_eq!(problems[0].severity, ProblemSeverity::Error);
        assert!(problems[0].title.contains("MissingMod"));
        assert!(problems.iter().any(|p| p.action == ProblemAction::OpenOverwrite));
        assert!(problems.iter().any(|p| p.title.contains("EmptyMod")));
        assert!(problems.iter().any(|p| p.action == ProblemAction::OpenCompat));
        assert!(!problems.iter().any(|p| p.title.contains("OffMod")));
    }
}
