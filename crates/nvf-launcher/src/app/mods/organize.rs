//! Milestone 4a list organization (`#7235` Wave 5a):
//! - Separator group actions beyond collapse/expand (enable/disable/select all in group, collapse others)
//! - Ignore missing data (per-mod suppression of `"empty"` / `"no-game-files"` warnings)
//! - Plugin load-order locks (pinning plugins during drag reorder, persisted in `<home>/plugin-locks.txt`)

use std::collections::HashSet;
use std::path::Path;

use fnv_install::{plugins, EngineHome, GameInstall};

use super::super::ModRow;

/// Home file storing lowercased mod names whose missing-data warning is ignored.
pub(in crate::app) const MOD_IGNORE_MISSING: &str = "mod-ignore-missing.txt";

/// Home file storing lowercased plugin names whose load-order slot is locked.
pub(in crate::app) const PLUGIN_LOCKS: &str = "plugin-locks.txt";

/// Maximum size read from `mod-ignore-missing.txt` or `plugin-locks.txt`.
const MAX_LIST_FILE_BYTES: u64 = 512 * 1024;

fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// Parses a line-delimited lowercase name set (ignoring blank lines and `#` comments).
pub(in crate::app) fn read_name_set(text: &str) -> HashSet<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_ascii_lowercase)
        .collect()
}

/// Formats a name set deterministically (sorted, one per line).
pub(in crate::app) fn write_name_set(names: &HashSet<String>) -> String {
    let mut sorted: Vec<&str> = names.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    if sorted.is_empty() {
        String::new()
    } else {
        let mut out = sorted.join("\n");
        out.push('\n');
        out
    }
}

/// Bounded read of a launcher home name-set file.
pub(in crate::app) fn load_home_name_set(home: &EngineHome, filename: &str) -> HashSet<String> {
    let path = home.root.join(filename);
    let Ok(meta) = std::fs::metadata(&path) else {
        return HashSet::new();
    };
    if !meta.is_file() || meta.len() > MAX_LIST_FILE_BYTES {
        return HashSet::new();
    }
    std::fs::read_to_string(&path)
        .map(|text| read_name_set(&text))
        .unwrap_or_default()
}

/// Persists a launcher home name-set file with `guard_write`, symlink refusal, and `--mo2` guard.
pub(in crate::app) fn save_home_name_set(
    home: &EngineHome,
    game: Option<&GameInstall>,
    filename: &str,
    names: &HashSet<String>,
    mo2_read_only: bool,
) -> Result<(), String> {
    if mo2_read_only {
        return Err("Cannot save launcher metadata while running in read-only MO2 mode.".into());
    }
    let path = home.root.join(filename);
    if is_symlink(&home.root) || is_symlink(&path) {
        return Err(format!("Refusing to write through symbolic link {}.", path.display()));
    }
    fnv_install::guard_write(&path, game).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&home.root).map_err(|e| format!("{}: {e}", home.root.display()))?;
    let body = write_name_set(names);
    std::fs::write(&path, body).map_err(|e| format!("{}: {e}", path.display()))
}

/// Returns the effective folder warning for `name`, suppressing `"empty"` / `"no-game-files"`
/// when the mod is listed in `ignored_missing`.
pub(in crate::app) fn effective_folder_warning<'a>(
    raw: &'a str,
    name: &str,
    ignored_missing: &HashSet<String>,
) -> &'a str {
    if !raw.is_empty() && ignored_missing.contains(&name.to_ascii_lowercase()) {
        ""
    } else {
        raw
    }
}

/// Returns the canonical indices of all non-separator mod rows belonging to separator `sep_index`
/// (from `sep_index + 1` until the next separator or end of list).
pub(in crate::app) fn separator_member_indices(rows: &[ModRow], sep_index: usize) -> Vec<usize> {
    if rows.get(sep_index).is_none_or(|r| !r.separator) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (i, row) in rows.iter().enumerate().skip(sep_index + 1) {
        if row.separator {
            break;
        }
        out.push(i);
    }
    out
}

/// Expands `keep_sep` and collapses all other separators in `rows`.
/// Returns `true` if any separator's collapsed state changed.
pub(in crate::app) fn collapse_other_separators(rows: &mut [ModRow], keep_sep: usize) -> bool {
    if rows.get(keep_sep).is_none_or(|r| !r.separator) {
        return false;
    }
    let mut changed = false;
    for (i, row) in rows.iter_mut().enumerate() {
        if !row.separator {
            continue;
        }
        let want_collapsed = i != keep_sep;
        if row.collapsed != want_collapsed {
            row.collapsed = want_collapsed;
            changed = true;
        }
    }
    changed
}

/// True when `plugin_name` is locked in load order (either `FalloutNV.esm` or explicitly locked).
pub(in crate::app) fn is_plugin_locked(plugin_name: &str, locked: &HashSet<String>) -> bool {
    plugin_name.eq_ignore_ascii_case("FalloutNV.esm")
        || locked.contains(&plugin_name.to_ascii_lowercase())
}

/// Moves one plugin entry from `from` to `to` while pinning all locked plugins (and `FalloutNV.esm`)
/// at their exact indices, mirroring [`super::list::reorder_mods`].
pub(in crate::app) fn reorder_plugins_respecting_locks(
    entries: &[plugins::PluginEntry],
    locked: &HashSet<String>,
    from: usize,
    to: usize,
) -> Vec<plugins::PluginEntry> {
    if from >= entries.len()
        || to >= entries.len()
        || from == to
        || is_plugin_locked(&entries[from].name, locked)
    {
        return entries.to_vec();
    }
    let mut moved = entries.to_vec();
    let item = moved.remove(from);
    moved.insert(to, item);
    let unlocked: Vec<plugins::PluginEntry> = moved
        .into_iter()
        .filter(|e| !is_plugin_locked(&e.name, locked))
        .collect();
    let mut unlocked = unlocked.into_iter();
    entries
        .iter()
        .map(|entry| {
            if is_plugin_locked(&entry.name, locked) {
                entry.clone()
            } else {
                unlocked.next().unwrap_or_else(|| entry.clone())
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_home(tag: &str) -> (EngineHome, PathBuf) {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("nvf-m4-org-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        (EngineHome::new(root.clone()), root)
    }

    fn mod_row(name: &str, on: bool) -> ModRow {
        ModRow::module(name.to_string(), on)
    }

    fn sep_row(name: &str, collapsed: bool) -> ModRow {
        ModRow {
            name: name.to_string(),
            on: false,
            separator: true,
            locked: false,
            colour: None,
            collapsed,
        }
    }

    fn plug(name: &str) -> plugins::PluginEntry {
        plugins::PluginEntry { name: name.to_string(), active: true }
    }

    #[test]
    fn separator_member_indices_and_collapse_others_behave_cleanly() {
        let mut rows = vec![
            sep_row("Core", true),
            mod_row("A", true),
            mod_row("B", false),
            sep_row("Visuals", false),
            mod_row("C", true),
        ];
        assert_eq!(separator_member_indices(&rows, 0), vec![1, 2]);
        assert_eq!(separator_member_indices(&rows, 3), vec![4]);
        assert_eq!(separator_member_indices(&rows, 1), Vec::<usize>::new());

        assert!(collapse_other_separators(&mut rows, 0));
        assert!(!rows[0].collapsed);
        assert!(rows[3].collapsed);
        assert!(!collapse_other_separators(&mut rows, 0));
    }

    #[test]
    fn ignore_missing_data_suppresses_warning_and_persists_safely() {
        let (home, root) = temp_home("ignore-missing");
        let mut ignored = HashSet::from(["myutil".to_string()]);
        assert_eq!(effective_folder_warning("no-game-files", "MyUtil", &ignored), "");
        assert_eq!(effective_folder_warning("no-game-files", "OtherMod", &ignored), "no-game-files");

        // MO2 read-only refusal
        assert!(save_home_name_set(&home, None, MOD_IGNORE_MISSING, &ignored, true).is_err());

        // Round-trip
        save_home_name_set(&home, None, MOD_IGNORE_MISSING, &ignored, false).unwrap();
        let loaded = load_home_name_set(&home, MOD_IGNORE_MISSING);
        assert_eq!(loaded, ignored);

        ignored.clear();
        save_home_name_set(&home, None, MOD_IGNORE_MISSING, &ignored, false).unwrap();
        assert!(load_home_name_set(&home, MOD_IGNORE_MISSING).is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reorder_plugins_pins_locked_entries_and_falloutnv_esm() {
        let entries = vec![
            plug("FalloutNV.esm"),
            plug("A.esp"),
            plug("Locked.esp"),
            plug("B.esp"),
            plug("C.esp"),
        ];
        let locked = HashSet::from(["locked.esp".to_string()]);

        // Dragging a locked plugin or FalloutNV.esm is a no-op.
        assert_eq!(reorder_plugins_respecting_locks(&entries, &locked, 0, 3), entries);
        assert_eq!(reorder_plugins_respecting_locks(&entries, &locked, 2, 4), entries);

        // Dragging A.esp past Locked.esp to index 4 keeps Locked.esp pinned at index 2.
        let reordered = reorder_plugins_respecting_locks(&entries, &locked, 1, 4);
        let names: Vec<&str> = reordered.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["FalloutNV.esm", "B.esp", "Locked.esp", "C.esp", "A.esp"]);
    }

    #[cfg(unix)]
    #[test]
    fn save_home_name_set_refuses_symlink_target() {
        use std::os::unix::fs::symlink;
        let (home, root) = temp_home("symlink-lock");
        let outside = root.join("outside.txt");
        symlink(&outside, home.root.join(PLUGIN_LOCKS)).unwrap();
        let set = HashSet::from(["a.esp".to_string()]);
        assert!(save_home_name_set(&home, None, PLUGIN_LOCKS, &set, false).is_err());
        assert!(!outside.exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
