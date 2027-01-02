//! Milestone 5a views over data the launcher already has (`#7235` Wave 6a):
//! - Separate Data tab: virtual merged file tree (loose files + Overwrite + opt-in off-thread BSA indexing)
//! - Problems list tab: aggregated missing masters, Overwrite files, missing mod folders,
//!   empty/no-game-files mods, feature overlaps, and compat warnings with jump actions
//! - Mod Information window: Files, Conflicts, Notes & Meta, Plugins, and Compat tabs

use std::collections::{HashMap, HashSet};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use fnv_install::{plugins, EngineHome, GameInstall};
use nvf_settings_layout::mod_runtime::{CompatStatus, ModAssessment};

use super::super::{App, ModRow};

static NOTE_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn is_symlink(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

/// Safe atomic note writer for `<home>/mod-meta/<mod>/note.txt`:
/// enforces `--mo2` read-only guard, rejects symlinked ancestors/targets, checks `guard_write`,
/// and writes via an exclusively created sibling temp file before atomic rename.
pub(in crate::app) fn write_mod_note_safe(
    home: &EngineHome,
    game: Option<&GameInstall>,
    mod_name: &str,
    content: &str,
    mo2_read_only: bool,
) -> Result<(), String> {
    if mo2_read_only {
        return Err("Cannot save mod notes while running in read-only MO2 mode.".into());
    }
    let mod_name = App::one_name(mod_name)?;
    let meta_root = home.root.join("mod-meta");
    let mod_dir = meta_root.join(&mod_name);
    let path = mod_dir.join("note.txt");
    for ancestor in [&home.root, &meta_root, &mod_dir, &path] {
        if is_symlink(ancestor) {
            return Err(format!("Refusing to write through symbolic link {}.", ancestor.display()));
        }
    }
    fnv_install::guard_write(&path, game).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&mod_dir).map_err(|e| format!("{}: {e}", mod_dir.display()))?;
    let canon_root = std::fs::canonicalize(&home.root).map_err(|e| format!("{}: {e}", home.root.display()))?;
    let canon_dir = std::fs::canonicalize(&mod_dir).map_err(|e| format!("{}: {e}", mod_dir.display()))?;
    if !canon_dir.starts_with(&canon_root) {
        return Err(format!("Refusing to write outside launcher home: {}.", mod_dir.display()));
    }
    let (tmp, mut file) = {
        let mut created = None;
        for _ in 0..64 {
            let seq = NOTE_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let candidate = mod_dir.join(format!(".note.txt.nvf-tmp-{}-{seq}", std::process::id()));
            fnv_install::guard_write(&candidate, game).map_err(|e| e.to_string())?;
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&candidate) {
                Ok(f) => {
                    created = Some((candidate, f));
                    break;
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("{}: {e}", candidate.display())),
            }
        }
        created.ok_or_else(|| "Could not allocate a unique temporary file for note.txt.".to_string())?
    };
    if let Err(e) = file.write_all(content.as_bytes()).and_then(|()| file.flush()) {
        drop(file);
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", tmp.display()));
    }
    drop(file);
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", path.display()));
    }
    Ok(())
}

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

/// Discovers `.bsa` files inside `dir` (non-recursively, rejecting symlinks) preserving
/// exact on-disk casing.
fn collect_dir_bsas(dir: &Path) -> Vec<(String, PathBuf)> {
    if is_symlink(dir) {
        return Vec::new();
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<(String, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let meta = std::fs::symlink_metadata(&p).ok()?;
            if !meta.is_file() {
                return None;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            if name.to_ascii_lowercase().ends_with(".bsa") {
                Some((name, p))
            } else {
                None
            }
        })
        .collect();
    names.sort_by_key(|(n, _)| n.to_ascii_lowercase());
    names
}

/// Discovers `(archive_label, full_path)` for `.bsa` archives in `Data/` and enabled mod folders
/// (checking each mod's `Data/` subfolder first, then mod root; rejecting symlinks & escapes).
/// Runs off-thread inside [`BsaIndexJob`].
pub(in crate::app) fn collect_bsa_paths(
    mods_dir: Option<&Path>,
    data_dir: Option<&Path>,
    enabled_mods: &[String],
    cancel: &AtomicBool,
) -> Vec<(String, PathBuf)> {
    // Keyed by lowercased archive filename -> (priority_rank, label, path) so shadowed archives
    // are deduplicated and winners are emitted in provider priority order.
    let mut by_name: HashMap<String, (usize, String, PathBuf)> = HashMap::new();
    let mut rank: usize = 0;
    if let Some(data) = data_dir {
        if cancel.load(Ordering::Relaxed) {
            return Vec::new();
        }
        for (name, path) in collect_dir_bsas(data) {
            let key = name.to_ascii_lowercase();
            by_name.insert(key, (rank, format!("BSA: {name}"), path));
            rank += 1;
        }
    }
    if let Some(mods_root) = mods_dir {
        if !is_symlink(mods_root) {
            for mod_name in enabled_mods {
                if cancel.load(Ordering::Relaxed) {
                    return Vec::new();
                }
                if App::one_name(mod_name).is_err() {
                    continue;
                }
                let Some(mod_dir) = fnv_install::child_ci(mods_root, mod_name) else {
                    continue;
                };
                if is_symlink(&mod_dir) {
                    continue;
                }
                // Check Data/ subfolder first (matching MO2/NVF layout), else top-level mod dir.
                let data_sub = fnv_install::child_ci(&mod_dir, "Data").filter(|p| !is_symlink(p) && p.is_dir());
                let scan_dir = data_sub.as_deref().unwrap_or(&mod_dir);
                for (leaf, path) in collect_dir_bsas(scan_dir) {
                    let key = leaf.to_ascii_lowercase();
                    by_name.insert(key, (rank, format!("BSA: {mod_name} ({leaf})"), path));
                    rank += 1;
                }
            }
        }
    }
    let mut ordered: Vec<(usize, String, PathBuf)> = by_name.into_values().collect();
    ordered.sort_by_key(|(r, _, _)| *r);
    ordered.into_iter().map(|(_, label, path)| (label, path)).collect()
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

/// Generation stamp pairing mod list mutations with scan results so stale BSA results are discarded.
pub(in crate::app) type BsaStamp = (u64, u64);

/// Cache key for the merged Data tab entry list.
pub(in crate::app) type DataCacheKey = (u64, u64, bool, Option<BsaStamp>, u64);

/// Cache key for the filtered Data tab row indices.
pub(in crate::app) type DataFilterCacheKey = (DataCacheKey, String, bool);

/// Background job handle for opt-in BSA discovery + indexing in the Data tab.
pub(in crate::app) struct BsaIndexJob {
    pub cancel: Arc<AtomicBool>,
    pub rx: std::sync::mpsc::Receiver<(BsaStamp, Vec<(String, String)>)>,
    pub stamp: BsaStamp,
}

impl BsaIndexJob {
    pub(in crate::app) fn spawn(
        mods_dir: Option<PathBuf>,
        data_dir: Option<PathBuf>,
        enabled_mods: Vec<String>,
        stamp: BsaStamp,
    ) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = Arc::clone(&cancel);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let bsas = collect_bsa_paths(mods_dir.as_deref(), data_dir.as_deref(), &enabled_mods, &cancel_bg);
            if cancel_bg.load(Ordering::Relaxed) {
                return;
            }
            let entries = index_bsa_entries(&bsas, &cancel_bg);
            if !cancel_bg.load(Ordering::Relaxed) {
                let _ = tx.send((stamp, entries));
            }
        });
        Self { cancel, rx, stamp }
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
    pub files_filtered: Vec<usize>,
    pub files_filtered_key: Option<(u64, String)>,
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

    #[test]
    fn write_mod_note_safe_enforces_mo2_and_symlink_safety() {
        let root = std::env::temp_dir().join(format!("nvf-m5-note-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let home = EngineHome::new(root.clone());

        assert!(write_mod_note_safe(&home, None, "MyMod", "hello", true).is_err());
        write_mod_note_safe(&home, None, "MyMod", "hello", false).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("mod-meta/MyMod/note.txt")).unwrap(), "hello");

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let outside = root.join("outside.txt");
            std::fs::create_dir_all(root.join("mod-meta/SymMod")).unwrap();
            symlink(&outside, root.join("mod-meta/SymMod/note.txt")).unwrap();
            assert!(write_mod_note_safe(&home, None, "SymMod", "nope", false).is_err());
            assert!(!outside.exists());

            // Linked mod-meta root must also be rejected.
            let root2 = std::env::temp_dir().join(format!("nvf-m5-note-root-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root2);
            let external_dir = root2.join("ext");
            let home2_dir = root2.join("home");
            std::fs::create_dir_all(&external_dir).unwrap();
            std::fs::create_dir_all(&home2_dir).unwrap();
            symlink(&external_dir, home2_dir.join("mod-meta")).unwrap();
            let home2 = EngineHome::new(home2_dir);
            assert!(write_mod_note_safe(&home2, None, "AnyMod", "nope", false).is_err());
            assert!(!external_dir.join("AnyMod").exists());
            let _ = std::fs::remove_dir_all(&root2);
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn collect_bsa_paths_prefers_data_subfolder_resolves_overrides_and_rejects_symlinks() {
        let root = std::env::temp_dir().join(format!("nvf-m5-bsa-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let data_dir = root.join("Data");
        let mods_dir = root.join("mods");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(mods_dir.join("ModA/Data")).unwrap();
        std::fs::create_dir_all(mods_dir.join("ModB")).unwrap();

        std::fs::write(data_dir.join("Shared.BSA"), b"").unwrap();
        std::fs::write(data_dir.join("BaseOnly.bsa"), b"").unwrap();
        std::fs::write(mods_dir.join("ModA/RootIgnored.bsa"), b"").unwrap();
        std::fs::write(mods_dir.join("ModA/Data/Shared.bsa"), b"").unwrap();
        std::fs::write(mods_dir.join("ModB/Extra.BSA"), b"").unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let outside = root.join("Outside.bsa");
            std::fs::write(&outside, b"").unwrap();
            symlink(&outside, mods_dir.join("ModB/Linked.bsa")).unwrap();
        }

        let cancel = AtomicBool::new(false);
        let found = collect_bsa_paths(
            Some(&mods_dir),
            Some(&data_dir),
            &["ModA".to_string(), "ModB".to_string()],
            &cancel,
        );
        // BaseOnly.bsa stays at Data priority; Shared.BSA overridden by ModA moves to ModA's priority
        // after BaseOnly.bsa; ModA/RootIgnored.bsa is skipped; ModB/Extra.BSA comes last; symlink skipped.
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].0, "BSA: BaseOnly.bsa");
        assert_eq!(found[1].0, "BSA: ModA (Shared.bsa)");
        assert_eq!(found[1].1, mods_dir.join("ModA/Data/Shared.bsa"));
        assert_eq!(found[2].0, "BSA: ModB (Extra.BSA)");
        assert_eq!(found[2].1, mods_dir.join("ModB/Extra.BSA"));

        let _ = std::fs::remove_dir_all(&root);
    }
}
