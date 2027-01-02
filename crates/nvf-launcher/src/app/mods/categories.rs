//! Milestone 4b categories & unmanaged/DLC rows (`#7235` Wave 5b):
//! - MO2-compatible `meta.ini` `[General] category=` read/write (preserving other sections/keys)
//! - Default FNV category catalog + optional `<home>/categories.dat` (`id|name|parent`)
//! - Read-only Unmanaged / DLC row detection from game `Data/` (never written to `mod-order.txt`)

use std::collections::HashSet;
use std::path::Path;

use fnv_install::{EngineHome, GameInstall};

/// Upper bound on `meta.ini` and `categories.dat` reads.
const MAX_META_BYTES: u64 = 256 * 1024;

/// Built-in default FNV categories (MO2-compatible IDs).
pub(in crate::app) const DEFAULT_CATEGORIES: &[(u32, &str)] = &[
    (1, "Animations"),
    (2, "Armour"),
    (3, "Audio"),
    (4, "Bug Fixes"),
    (5, "Gameplay"),
    (6, "Models & Textures"),
    (7, "Overhauls"),
    (8, "Patches"),
    (9, "Quests"),
    (10, "User Interface"),
    (11, "Utilities"),
    (12, "Weapons"),
];

/// Official Fallout: New Vegas DLC master filenames mapped to MO2-style display labels.
const OFFICIAL_DLCS: &[(&str, &str)] = &[
    ("deadmoney.esm", "DLC: DeadMoney"),
    ("honesthearts.esm", "DLC: HonestHearts"),
    ("oldworldblues.esm", "DLC: OldWorldBlues"),
    ("lonesomeroad.esm", "DLC: LonesomeRoad"),
    ("gunrunnersarsenal.esm", "DLC: GunRunnersArsenal"),
    ("caravanpack.esm", "DLC: CaravanPack"),
    ("classicpack.esm", "DLC: ClassicPack"),
    ("mercenarypack.esm", "DLC: MercenaryPack"),
    ("tribalpack.esm", "DLC: TribalPack"),
];

/// Read-only unmanaged or DLC entry discovered in the game's `Data/` folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct UnmanagedRow {
    pub name: String,
    pub kind: &'static str,
    pub plugins: Vec<String>,
}

fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// Loads the category catalog from `<home>/categories.dat` (`id|name|parent`), falling back
/// to [`DEFAULT_CATEGORIES`] when absent or empty.
pub(in crate::app) fn load_category_catalog(home: &EngineHome) -> Vec<(u32, String)> {
    let path = home.root.join("categories.dat");
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.is_file() && meta.len() <= MAX_META_BYTES {
            if let Ok(text) = std::fs::read_to_string(&path) {
                let mut out = Vec::new();
                for line in text.lines() {
                    let s = line.trim();
                    if s.is_empty() || s.starts_with('#') {
                        continue;
                    }
                    let mut parts = s.split('|');
                    if let (Some(id_s), Some(name)) = (parts.next(), parts.next()) {
                        if let Ok(id) = id_s.trim().parse::<u32>() {
                            let name = name.trim();
                            if id > 0 && !name.is_empty() {
                                out.push((id, name.to_string()));
                            }
                        }
                    }
                }
                if !out.is_empty() {
                    return out;
                }
            }
        }
    }
    DEFAULT_CATEGORIES.iter().map(|&(id, name)| (id, name.to_string())).collect()
}

/// Parses MO2's `[General] category="1,5,"` field from `meta.ini` text into deduplicated
/// positive category IDs in order.
pub(in crate::app) fn parse_meta_categories(text: &str) -> Vec<u32> {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut in_general = false;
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
        let Some((key, val)) = s.split_once('=') else { continue };
        if key.trim().eq_ignore_ascii_case("category") {
            let clean = val.trim().trim_matches('"');
            let mut out = Vec::new();
            let mut seen = HashSet::new();
            for token in clean.split(',') {
                if let Ok(id) = token.trim().parse::<u32>() {
                    if id > 0 && seen.insert(id) {
                        out.push(id);
                    }
                }
            }
            return out;
        }
    }
    Vec::new()
}

/// Bounded read of `<folder>/meta.ini` `[General] category=` IDs.
pub(in crate::app) fn read_mod_categories(folder: &Path) -> Vec<u32> {
    let path = folder.join("meta.ini");
    let Ok(meta) = std::fs::metadata(&path) else {
        return Vec::new();
    };
    if !meta.is_file() || meta.len() > MAX_META_BYTES {
        return Vec::new();
    }
    std::fs::read_to_string(&path)
        .map(|text| parse_meta_categories(&text))
        .unwrap_or_default()
}

/// Formats category IDs into MO2's `category="1,5,"` value format.
pub(in crate::app) fn format_meta_category_value(ids: &[u32]) -> String {
    let mut dedup = Vec::new();
    let mut seen = HashSet::new();
    for &id in ids {
        if id > 0 && seen.insert(id) {
            dedup.push(id.to_string());
        }
    }
    if dedup.is_empty() {
        "\"\"".to_string()
    } else {
        format!("\"{},\"", dedup.join(","))
    }
}

/// Updates `[General] category=...` inside existing `meta.ini` text while preserving all
/// other sections, keys, and comments verbatim.
pub(in crate::app) fn apply_meta_categories(existing: &str, ids: &[u32]) -> String {
    let value = format_meta_category_value(ids);
    let new_line = format!("category={value}");
    if existing.trim().is_empty() {
        return format!("[General]\n{new_line}\n");
    }
    let has_bom = existing.starts_with('\u{FEFF}');
    let body = existing.strip_prefix('\u{FEFF}').unwrap_or(existing);
    let mut out: Vec<String> = Vec::new();
    let mut in_general = false;
    let mut saw_general = false;
    let mut replaced = false;

    for line in body.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
            if in_general && !replaced {
                out.push(new_line.clone());
                replaced = true;
            }
            in_general = rest.trim().eq_ignore_ascii_case("General");
            if in_general {
                saw_general = true;
            }
            out.push(line.to_string());
            continue;
        }
        if in_general {
            if let Some((k, _)) = trimmed.split_once('=') {
                if k.trim().eq_ignore_ascii_case("category") {
                    if !replaced {
                        out.push(new_line.clone());
                        replaced = true;
                    }
                    continue;
                }
            }
        }
        out.push(line.to_string());
    }
    if !replaced {
        if !saw_general {
            out.push("[General]".to_string());
        }
        out.push(new_line);
    }
    let mut result = String::new();
    if has_bom {
        result.push('\u{FEFF}');
    }
    result.push_str(&out.join("\n"));
    result.push('\n');
    result
}

/// Writes `[General] category=` into `<folder>/meta.ini` for NVForever-managed mods.
/// Refuses `--mo2` read-only instances, symlink targets, and `guard_write` violations.
pub(in crate::app) fn write_mod_categories(
    folder: &Path,
    game: Option<&GameInstall>,
    ids: &[u32],
    mo2_read_only: bool,
) -> Result<(), String> {
    if mo2_read_only {
        return Err("Cannot edit mod categories while running in read-only MO2 mode.".into());
    }
    if is_symlink(folder) {
        return Err(format!("Refusing to write through symbolic link {}.", folder.display()));
    }
    let path = folder.join("meta.ini");
    if is_symlink(&path) {
        return Err(format!("Refusing to write through symbolic link {}.", path.display()));
    }
    fnv_install::guard_write(&path, game).map_err(|e| e.to_string())?;
    let existing = match std::fs::metadata(&path) {
        Ok(m) if m.is_file() && m.len() <= MAX_META_BYTES => std::fs::read_to_string(&path).unwrap_or_default(),
        Ok(m) if m.len() > MAX_META_BYTES => {
            return Err(format!("{} is too large to edit safely.", path.display()));
        }
        _ => String::new(),
    };
    let updated = apply_meta_categories(&existing, ids);
    std::fs::write(&path, updated).map_err(|e| format!("{}: {e}", path.display()))
}

/// Formats category IDs as comma-separated human names using `catalog`.
pub(in crate::app) fn format_category_names(ids: &[u32], catalog: &[(u32, String)]) -> String {
    let mut names = Vec::new();
    for &id in ids {
        if let Some((_, label)) = catalog.iter().find(|(cid, _)| *cid == id) {
            names.push(label.as_str());
        }
    }
    names.join(", ")
}

/// Detects read-only official DLCs and unmanaged `.esm`/`.esp` plugins in `data_plugins`
/// (excluding `FalloutNV.esm` and plugins already owned by managed mods).
pub(in crate::app) fn detect_unmanaged_dlc_rows(
    data_plugins: &[String],
    managed_plugins: &HashSet<String>,
) -> Vec<UnmanagedRow> {
    let mut rows = Vec::new();
    let mut seen_dlc: HashSet<&'static str> = HashSet::new();
    let mut other_unmanaged: Vec<String> = Vec::new();

    for name in data_plugins {
        let lower = name.to_ascii_lowercase();
        if lower == "falloutnv.esm" || managed_plugins.contains(&lower) {
            continue;
        }
        if let Some(&(_, label)) = OFFICIAL_DLCS.iter().find(|&&(file, _)| file == lower) {
            if seen_dlc.insert(label) {
                rows.push(UnmanagedRow {
                    name: label.to_string(),
                    kind: "DLC",
                    plugins: vec![name.clone()],
                });
            }
        } else if lower.ends_with(".esm") || lower.ends_with(".esp") {
            other_unmanaged.push(name.clone());
        }
    }
    rows.sort_by_key(|r| r.name.to_ascii_lowercase());
    other_unmanaged.sort_by_key(|n| n.to_ascii_lowercase());
    for plug in other_unmanaged {
        let stem = Path::new(&plug).file_stem().and_then(|s| s.to_str()).unwrap_or(&plug);
        rows.push(UnmanagedRow {
            name: format!("Unmanaged: {stem}"),
            kind: "Unmanaged",
            plugins: vec![plug],
        });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("nvf-m4-cat-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn meta_categories_parse_and_roundtrip_preserving_other_sections() {
        let initial = "\u{FEFF}[General]\nmodid=12345\nversion=1.2\ncategory=\"4,10,\"\n[installedFiles]\nsize=1\n";
        assert_eq!(parse_meta_categories(initial), vec![4, 10]);

        let updated = apply_meta_categories(initial, &[4, 11, 4]);
        assert!(updated.contains("modid=12345"));
        assert!(updated.contains("[installedFiles]\nsize=1"));
        assert_eq!(parse_meta_categories(&updated), vec![4, 11]);

        let cleared = apply_meta_categories(&updated, &[]);
        assert_eq!(parse_meta_categories(&cleared), Vec::<u32>::new());
    }

    #[test]
    fn write_mod_categories_enforces_mo2_and_symlink_safety() {
        let root = temp_dir("write-cat");
        let mod_dir = root.join("MyMod");
        std::fs::create_dir_all(&mod_dir).unwrap();

        // --mo2 read-only refusal
        assert!(write_mod_categories(&mod_dir, None, &[4], true).is_err());

        // Happy path
        write_mod_categories(&mod_dir, None, &[4, 11], false).unwrap();
        assert_eq!(read_mod_categories(&mod_dir), vec![4, 11]);

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let outside = root.join("outside.ini");
            let link_mod = root.join("LinkedMod");
            std::fs::create_dir_all(&link_mod).unwrap();
            symlink(&outside, link_mod.join("meta.ini")).unwrap();
            assert!(write_mod_categories(&link_mod, None, &[4], false).is_err());
            assert!(!outside.exists());
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn detect_unmanaged_dlc_rows_separates_official_dlcs_and_unmanaged_plugins() {
        let data = vec![
            "FalloutNV.esm".to_string(),
            "DeadMoney.esm".to_string(),
            "HonestHearts.esm".to_string(),
            "ManagedMod.esp".to_string(),
            "LooseCustom.esp".to_string(),
        ];
        let managed = HashSet::from(["managedmod.esp".to_string()]);
        let rows = detect_unmanaged_dlc_rows(&data, &managed);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].name, "DLC: DeadMoney");
        assert_eq!(rows[0].kind, "DLC");
        assert_eq!(rows[1].name, "DLC: HonestHearts");
        assert_eq!(rows[2].name, "Unmanaged: LooseCustom");
        assert_eq!(rows[2].kind, "Unmanaged");
    }
}
