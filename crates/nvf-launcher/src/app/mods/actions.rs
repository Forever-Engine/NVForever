//! Milestone 3 small list actions (`#7235` Wave 3a):
//! - Bounded 50-step in-memory undo/redo stack for list & metadata edits
//! - Create empty mod (with M0 reserved-folder refusal, `guard_write`, and `--mo2` read-only guard)
//! - Export the mod list (CSV / plain text, honoring current filter/view order & canonical priorities)
//! - Enable / disable all visible non-separator rows as a single undoable step

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use fnv_install::{plugins, EngineHome, GameInstall};

use super::super::{App, ModRow};

/// Maximum number of undoable list/metadata states kept in memory (`#7235` M3).
pub(in crate::app) const MAX_UNDO_STEPS: usize = 50;

/// Snapshot of in-memory list state restored by undo/redo.
/// Disk-mutating operations (create empty mod, rename, recycle, overwrite-to-mod, install)
/// act as history boundaries and clear the stack so undo never drifts from disk.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) struct ModListSnapshot {
    pub label: String,
    pub mod_rows: Vec<ModRow>,
    pub plugin_order: Option<Vec<plugins::PluginEntry>>,
    pub plugin_ticks: HashMap<String, HashSet<String>>,
}

/// Bounded in-memory undo/redo stack for mod list and plugin order edits.
#[derive(Default, Debug)]
pub(in crate::app) struct ModUndoStack {
    undo: VecDeque<ModListSnapshot>,
    redo: Vec<ModListSnapshot>,
}

impl ModUndoStack {
    pub(in crate::app) fn push(
        &mut self,
        label: impl Into<String>,
        mod_rows: Vec<ModRow>,
        plugin_order: Option<Vec<plugins::PluginEntry>>,
        plugin_ticks: HashMap<String, HashSet<String>>,
    ) {
        if self.undo.len() >= MAX_UNDO_STEPS {
            self.undo.pop_front();
        }
        self.undo.push_back(ModListSnapshot {
            label: label.into(),
            mod_rows,
            plugin_order,
            plugin_ticks,
        });
        self.redo.clear();
    }

    pub(in crate::app) fn undo(
        &mut self,
        cur_rows: Vec<ModRow>,
        cur_plugins: Option<Vec<plugins::PluginEntry>>,
        cur_ticks: HashMap<String, HashSet<String>>,
    ) -> Option<ModListSnapshot> {
        let prev = self.undo.pop_back()?;
        self.redo.push(ModListSnapshot {
            label: prev.label.clone(),
            mod_rows: cur_rows,
            plugin_order: cur_plugins,
            plugin_ticks: cur_ticks,
        });
        Some(prev)
    }

    pub(in crate::app) fn redo(
        &mut self,
        cur_rows: Vec<ModRow>,
        cur_plugins: Option<Vec<plugins::PluginEntry>>,
        cur_ticks: HashMap<String, HashSet<String>>,
    ) -> Option<ModListSnapshot> {
        let next = self.redo.pop()?;
        if self.undo.len() >= MAX_UNDO_STEPS {
            self.undo.pop_front();
        }
        self.undo.push_back(ModListSnapshot {
            label: next.label.clone(),
            mod_rows: cur_rows,
            plugin_order: cur_plugins,
            plugin_ticks: cur_ticks,
        });
        Some(next)
    }

    pub(in crate::app) fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    pub(in crate::app) fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub(in crate::app) fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub(in crate::app) fn undo_label(&self) -> Option<&str> {
        self.undo.back().map(|s| s.label.as_str())
    }

    pub(in crate::app) fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|s| s.label.as_str())
    }
}

fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// Validates and creates an empty mod folder under `<home>/mods/<name>/` with a minimal
/// MO2-compatible `meta.ini`. Refuses `--mo2` read-only instances, M0 reserved names,
/// separator suffixes, path traversal, case-insensitive collisions, unsafe symlinks, and
/// any destination rejected by `fnv_install::guard_write`.
pub(in crate::app) fn create_empty_mod_dir(
    home: &EngineHome,
    game: Option<&GameInstall>,
    raw_name: &str,
    existing_rows: &[ModRow],
    mo2_read_only: bool,
) -> Result<String, String> {
    if mo2_read_only {
        return Err("Cannot create an empty mod while running against a read-only MO2 instance.".into());
    }
    let name = App::one_name(raw_name)?;
    if name.to_ascii_lowercase().ends_with("_separator") {
        return Err(format!("{name} ends with _separator, which is reserved for mod list separators. Pick another name."));
    }
    if plugins::not_a_mod_folder(&name) || plugins::skip_plugin_dir(&name) {
        return Err(format!("{name} is a name the game uses for its own folders in the mods folder. Pick another name."));
    }
    if existing_rows.iter().any(|r| !r.separator && r.name.eq_ignore_ascii_case(&name)) {
        return Err(format!("A mod named {name} is already in the list."));
    }
    let mods_dir = home.mods();
    if is_symlink(&mods_dir) {
        return Err(format!("Refusing to create a mod inside symbolic link {}.", mods_dir.display()));
    }
    fnv_install::guard_write(&mods_dir, game).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&mods_dir).map_err(|e| format!("{}: {e}", mods_dir.display()))?;
    if fnv_install::child_ci(&mods_dir, &name).is_some() {
        return Err(format!("That folder ({name}) already exists in the mods folder."));
    }
    let target = mods_dir.join(&name);
    if is_symlink(&target) {
        return Err(format!("Refusing to write through symbolic link {}.", target.display()));
    }
    fnv_install::guard_write(&target, game).map_err(|e| e.to_string())?;
    let meta = target.join("meta.ini");
    fnv_install::guard_write(&meta, game).map_err(|e| e.to_string())?;
    std::fs::create_dir(&target).map_err(|e| format!("{}: {e}", target.display()))?;
    if let Err(e) = std::fs::write(&meta, "[General]\nmodid=0\nversion=\nnewestVersion=\nnotes=\n") {
        let _ = std::fs::remove_dir_all(&target);
        return Err(format!("{}: {e}", meta.display()));
    }
    Ok(name)
}

/// Format for exporting the mod list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum ExportFormat {
    Csv,
    PlainText,
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

/// Formats `rows` in `indices` order (honoring active filters/sort) as MO2-compatible CSV
/// or plain text. CSV priorities reflect each row's canonical non-separator ordinal in `rows`.
pub(in crate::app) fn format_mod_list_export(rows: &[ModRow], indices: &[usize], format: ExportFormat) -> String {
    let mut out = String::new();
    match format {
        ExportFormat::Csv => {
            out.push_str("#Mod_Priority,#Mod_Status,#Mod_Name\n");
            let mut canonical_prio = vec![None; rows.len()];
            let mut prio = 0usize;
            for (i, row) in rows.iter().enumerate() {
                if !row.separator {
                    canonical_prio[i] = Some(prio);
                    prio += 1;
                }
            }
            for &idx in indices {
                let Some(row) = rows.get(idx) else { continue };
                if row.separator {
                    let sep_name = format!("{}_separator", row.name);
                    out.push_str(&format!(",\"\",{}\n", csv_escape(&sep_name)));
                } else {
                    let status = if row.on { "+" } else { "-" };
                    let p = canonical_prio[idx].unwrap_or(0);
                    out.push_str(&format!("{p},{status},{}\n", csv_escape(&row.name)));
                }
            }
        }
        ExportFormat::PlainText => {
            for &idx in indices {
                let Some(row) = rows.get(idx) else { continue };
                if row.separator {
                    out.push_str(&format!("=== {} ===\n", row.name));
                } else {
                    let prefix = if row.on { '+' } else { '-' };
                    out.push_str(&format!("{prefix}{}\n", row.name));
                }
            }
        }
    }
    out
}

/// Writes an exported mod list to `<home>/exports/<profile>.csv` (or `.txt`),
/// guarded by `fnv_install::guard_write` and refusing symlink targets.
pub(in crate::app) fn write_mod_list_export(
    home: &EngineHome,
    game: Option<&GameInstall>,
    profile_name: Option<&str>,
    content: &str,
    format: ExportFormat,
) -> Result<PathBuf, String> {
    let dir = home.root.join("exports");
    if is_symlink(&dir) {
        return Err(format!("Refusing to write through symbolic link {}.", dir.display()));
    }
    fnv_install::guard_write(&dir, game).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let stem: String = profile_name
        .unwrap_or("modlist")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') { c } else { '_' })
        .collect();
    let stem = if stem.is_empty() { "modlist".to_string() } else { stem };
    let ext = match format {
        ExportFormat::Csv => "csv",
        ExportFormat::PlainText => "txt",
    };
    let path: PathBuf = Path::new(&dir).join(format!("{stem}.{ext}"));
    if is_symlink(&path) {
        return Err(format!("Refusing to write through symbolic link {}.", path.display()));
    }
    fnv_install::guard_write(&path, game).map_err(|e| e.to_string())?;
    std::fs::write(&path, content).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// Returns canonical row indices from `visible_indices` that are non-separator mods whose
/// enabled state differs from `enable`.
pub(in crate::app) fn visible_toggle_targets(rows: &[ModRow], visible_indices: &[usize], enable: bool) -> Vec<usize> {
    visible_indices
        .iter()
        .copied()
        .filter(|&i| rows.get(i).is_some_and(|r| !r.separator && r.on != enable))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_home(tag: &str) -> (EngineHome, PathBuf) {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("nvf-m3-actions-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let home = EngineHome::new(root.clone());
        (home, root)
    }

    fn mod_row(name: &str, on: bool) -> ModRow {
        ModRow::module(name.to_string(), on)
    }

    fn sep_row(name: &str) -> ModRow {
        ModRow {
            name: name.to_string(),
            on: false,
            separator: true,
            locked: false,
            colour: None,
            collapsed: false,
        }
    }

    #[test]
    fn undo_stack_respects_50_step_cap_and_restores_plugin_ticks() {
        let mut stack = ModUndoStack::default();
        for i in 0..60 {
            let mut ticks = HashMap::new();
            ticks.insert(format!("Mod{i}"), HashSet::from([format!("p{i}.esp")]));
            stack.push(format!("step {i}"), vec![mod_row(&format!("Mod{i}"), true)], None, ticks);
        }
        assert!(stack.can_undo());
        assert!(!stack.can_redo());
        assert_eq!(stack.undo_label(), Some("step 59"));

        let mut undone = 0;
        let mut cur = vec![mod_row("Current", true)];
        let mut cur_ticks = HashMap::new();
        while let Some(prev) = stack.undo(cur.clone(), None, cur_ticks.clone()) {
            cur = prev.mod_rows;
            cur_ticks = prev.plugin_ticks;
            undone += 1;
        }
        assert_eq!(undone, MAX_UNDO_STEPS);
        assert_eq!(cur[0].name, "Mod10");
        assert!(cur_ticks.get("Mod10").is_some_and(|s| s.contains("p10.esp")));
        assert!(!stack.can_undo());
        assert!(stack.can_redo());

        // Redo restores step 11.
        let redone = stack.redo(cur, None, cur_ticks).unwrap();
        assert_eq!(redone.mod_rows[0].name, "Mod11");
        assert!(redone.plugin_ticks.get("Mod11").is_some_and(|s| s.contains("p11.esp")));
        assert!(stack.can_undo());

        // New push clears redo stack.
        stack.push("new edit", redone.mod_rows, None, redone.plugin_ticks);
        assert!(!stack.can_redo());

        // Clear empties both stacks (profile switch/reload).
        stack.clear();
        assert!(!stack.can_undo());
        assert!(!stack.can_redo());
    }

    #[test]
    fn create_empty_mod_refuses_mo2_reserved_names_traversal_and_collisions() {
        let (home, root) = temp_home("create-empty");
        let existing = vec![mod_row("AlreadyHere", true)];

        // --mo2 read-only refusal
        assert!(create_empty_mod_dir(&home, None, "FreshMod", &existing, true).is_err());

        // M0 reserved names & path traversal
        for bad in ["", "   ", "..", "a/b", "a\\b", "Config", "Sound", "Meshes", "Core_separator", "CON"] {
            assert!(
                create_empty_mod_dir(&home, None, bad, &existing, false).is_err(),
                "expected refusal for {bad:?}"
            );
        }

        // Case-insensitive list collision
        assert!(create_empty_mod_dir(&home, None, "alreadyhere", &existing, false).is_err());

        // Happy path creates folder + meta.ini
        let created = create_empty_mod_dir(&home, None, "My Empty Mod", &existing, false).unwrap();
        assert_eq!(created, "My Empty Mod");
        let dir = home.mods().join("My Empty Mod");
        assert!(dir.is_dir());
        assert!(dir.join("meta.ini").is_file());

        // Case-insensitive disk collision
        assert!(create_empty_mod_dir(&home, None, "my empty mod", &[], false).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn visible_toggle_targets_only_touches_visible_non_separator_rows() {
        let rows = vec![
            sep_row("Core"),
            mod_row("VisibleOff", false),
            mod_row("HiddenOff", false),
            mod_row("VisibleOn", true),
        ];
        // Suppose filter shows rows [0 (sep), 1 (VisibleOff), 3 (VisibleOn)] and hides 2 (HiddenOff)
        let visible = vec![0, 1, 3];
        assert_eq!(visible_toggle_targets(&rows, &visible, true), vec![1]);
        assert_eq!(visible_toggle_targets(&rows, &visible, false), vec![3]);
    }

    #[test]
    fn format_mod_list_export_preserves_canonical_priority_and_empty_filter() {
        let rows = vec![
            sep_row("Visuals"),
            mod_row("Mod, \"Alpha\"", true), // canonical prio 0
            mod_row("Mod Beta", false),      // canonical prio 1
        ];
        // Filtered/sorted view showing Beta then Alpha retains canonical priorities 1 and 0.
        let csv = format_mod_list_export(&rows, &[2, 1], ExportFormat::Csv);
        assert_eq!(
            csv,
            "#Mod_Priority,#Mod_Status,#Mod_Name\n1,-,Mod Beta\n0,+,\"Mod, \"\"Alpha\"\"\"\n"
        );
        // Empty filtered result stays header-only (never falls back to all rows).
        assert_eq!(
            format_mod_list_export(&rows, &[], ExportFormat::Csv),
            "#Mod_Priority,#Mod_Status,#Mod_Name\n"
        );
        let txt = format_mod_list_export(&rows, &[2, 1], ExportFormat::PlainText);
        assert_eq!(txt, "-Mod Beta\n+Mod, \"Alpha\"\n");
    }

    #[cfg(unix)]
    #[test]
    fn create_empty_mod_refuses_symlinked_mods_root() {
        use std::os::unix::fs::symlink;
        let (home, root) = temp_home("create-symlink-root");
        let outside = root.join("outside-mods");
        std::fs::create_dir_all(&outside).unwrap();
        symlink(&outside, home.mods()).unwrap();

        assert!(create_empty_mod_dir(&home, None, "EscapedMod", &[], false).is_err());
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "external dir must remain empty");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn write_mod_list_export_refuses_symlink_dir_and_file() {
        use std::os::unix::fs::symlink;
        let (home, root) = temp_home("export-symlink");
        let outside = root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        symlink(&outside, home.root.join("exports")).unwrap();
        assert!(write_mod_list_export(&home, None, Some("prof"), "data", ExportFormat::Csv).is_err());

        std::fs::remove_file(home.root.join("exports")).unwrap();
        std::fs::create_dir_all(home.root.join("exports")).unwrap();
        symlink(outside.join("escape.csv"), home.root.join("exports").join("prof.csv")).unwrap();
        assert!(write_mod_list_export(&home, None, Some("prof"), "data", ExportFormat::Csv).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }
}
