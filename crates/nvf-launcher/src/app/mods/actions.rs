//! Milestone 3 small list actions (`#7235` Wave 3a):
//! - Bounded 50-step in-memory undo/redo stack for list & metadata edits
//! - Create empty mod (with M0 reserved-folder refusal and `--mo2` read-only guard)
//! - Export the mod list (CSV / plain text, honoring current filter/view order)
//! - Enable / disable all visible non-separator rows as a single undoable step

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use fnv_install::{plugins, EngineHome};

use super::super::{App, ModRow};

/// Maximum number of undoable list/metadata states kept in memory (`#7235` M3).
pub(in crate::app) const MAX_UNDO_STEPS: usize = 50;

/// Snapshot of in-memory list state restored by undo/redo.
/// Destructive disk operations are never pushed here; they remain guarded by
/// Recycle Bin / Trash and dated backups.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) struct ModListSnapshot {
    pub label: String,
    pub mod_rows: Vec<ModRow>,
    pub plugin_order: Option<Vec<plugins::PluginEntry>>,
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
    ) {
        if self.undo.len() >= MAX_UNDO_STEPS {
            self.undo.pop_front();
        }
        self.undo.push_back(ModListSnapshot {
            label: label.into(),
            mod_rows,
            plugin_order,
        });
        self.redo.clear();
    }

    pub(in crate::app) fn undo(
        &mut self,
        cur_rows: Vec<ModRow>,
        cur_plugins: Option<Vec<plugins::PluginEntry>>,
    ) -> Option<ModListSnapshot> {
        let prev = self.undo.pop_back()?;
        self.redo.push(ModListSnapshot {
            label: prev.label.clone(),
            mod_rows: cur_rows,
            plugin_order: cur_plugins,
        });
        Some(prev)
    }

    pub(in crate::app) fn redo(
        &mut self,
        cur_rows: Vec<ModRow>,
        cur_plugins: Option<Vec<plugins::PluginEntry>>,
    ) -> Option<ModListSnapshot> {
        let next = self.redo.pop()?;
        if self.undo.len() >= MAX_UNDO_STEPS {
            self.undo.pop_front();
        }
        self.undo.push_back(ModListSnapshot {
            label: next.label.clone(),
            mod_rows: cur_rows,
            plugin_order: cur_plugins,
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

/// Validates and creates an empty mod folder under `<home>/mods/<name>/` with a minimal
/// MO2-compatible `meta.ini`. Refuses `--mo2` read-only instances, M0 reserved names,
/// separator suffixes, path traversal, and case-insensitive collisions.
pub(in crate::app) fn create_empty_mod_dir(
    home: &EngineHome,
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
    std::fs::create_dir_all(&mods_dir).map_err(|e| format!("{}: {e}", mods_dir.display()))?;
    if fnv_install::child_ci(&mods_dir, &name).is_some() {
        return Err(format!("That folder ({name}) already exists in the mods folder."));
    }
    let target = mods_dir.join(&name);
    std::fs::create_dir(&target).map_err(|e| format!("{}: {e}", target.display()))?;
    let meta = target.join("meta.ini");
    let _ = std::fs::write(&meta, "[General]\nmodid=0\nversion=\nnewestVersion=\nnotes=\n");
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
/// or plain text.
pub(in crate::app) fn format_mod_list_export(rows: &[ModRow], indices: &[usize], format: ExportFormat) -> String {
    let mut out = String::new();
    match format {
        ExportFormat::Csv => {
            out.push_str("#Mod_Priority,#Mod_Status,#Mod_Name\n");
            let mut prio = 0usize;
            for &idx in indices {
                let Some(row) = rows.get(idx) else { continue };
                if row.separator {
                    let sep_name = format!("{}_separator", row.name);
                    out.push_str(&format!(",\"\",{}\n", csv_escape(&sep_name)));
                } else {
                    let status = if row.on { "+" } else { "-" };
                    out.push_str(&format!("{prio},{status},{}\n", csv_escape(&row.name)));
                    prio += 1;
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

/// Writes an exported mod list to `<home>/exports/modlist-<profile>.csv` (or `.txt`),
/// returning the written file path. Never touches game or `--mo2` directories.
pub(in crate::app) fn write_mod_list_export(
    home: &EngineHome,
    profile_name: Option<&str>,
    content: &str,
    format: ExportFormat,
) -> Result<PathBuf, String> {
    let dir = home.root.join("exports");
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
    fn undo_stack_respects_50_step_cap_and_redo_lifecycle() {
        let mut stack = ModUndoStack::default();
        for i in 0..60 {
            stack.push(format!("step {i}"), vec![mod_row(&format!("Mod{i}"), true)], None);
        }
        assert!(stack.can_undo());
        assert!(!stack.can_redo());
        assert_eq!(stack.undo_label(), Some("step 59"));

        let mut undone = 0;
        let mut cur = vec![mod_row("Current", true)];
        while let Some(prev) = stack.undo(cur.clone(), None) {
            cur = prev.mod_rows;
            undone += 1;
        }
        assert_eq!(undone, MAX_UNDO_STEPS);
        assert_eq!(cur[0].name, "Mod10");
        assert!(!stack.can_undo());
        assert!(stack.can_redo());

        // Redo restores step 11.
        let redone = stack.redo(cur, None).unwrap();
        assert_eq!(redone.mod_rows[0].name, "Mod11");
        assert!(stack.can_undo());

        // New push clears redo stack.
        stack.push("new edit", redone.mod_rows, None);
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
        assert!(create_empty_mod_dir(&home, "FreshMod", &existing, true).is_err());

        // M0 reserved names & path traversal
        for bad in ["", "   ", "..", "a/b", "a\\b", "Config", "Sound", "Meshes", "Core_separator", "CON"] {
            assert!(
                create_empty_mod_dir(&home, bad, &existing, false).is_err(),
                "expected refusal for {bad:?}"
            );
        }

        // Case-insensitive list collision
        assert!(create_empty_mod_dir(&home, "alreadyhere", &existing, false).is_err());

        // Happy path creates folder + meta.ini
        let created = create_empty_mod_dir(&home, "My Empty Mod", &existing, false).unwrap();
        assert_eq!(created, "My Empty Mod");
        let dir = home.mods().join("My Empty Mod");
        assert!(dir.is_dir());
        assert!(dir.join("meta.ini").is_file());

        // Case-insensitive disk collision
        assert!(create_empty_mod_dir(&home, "my empty mod", &[], false).is_err());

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
    fn format_mod_list_export_csv_and_plain_text_honor_order_and_quoting() {
        let rows = vec![
            sep_row("Visuals"),
            mod_row("Mod, \"Alpha\"", true),
            mod_row("Mod Beta", false),
        ];
        let csv = format_mod_list_export(&rows, &[0, 1, 2], ExportFormat::Csv);
        assert_eq!(
            csv,
            "#Mod_Priority,#Mod_Status,#Mod_Name\n,\"\",Visuals_separator\n0,+,\"Mod, \"\"Alpha\"\"\"\n1,-,Mod Beta\n"
        );
        let txt = format_mod_list_export(&rows, &[2, 1], ExportFormat::PlainText);
        assert_eq!(txt, "-Mod Beta\n+Mod, \"Alpha\"\n");
    }
}
