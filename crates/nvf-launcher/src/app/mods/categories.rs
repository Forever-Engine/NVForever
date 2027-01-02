//! Milestone 4b categories & unmanaged/DLC rows (`#7235` Wave 5b):
//! - MO2-compatible `meta.ini` `[General] category=` read/write (preserving other sections, keys, CRLF, and final-newline state)
//! - Default FNV category catalog + optional `<home>/categories.dat` (`id|name|parent`, BOM-safe)
//! - Read-only Unmanaged / DLC row detection from game `Data/` (never written to `mod-order.txt`)

use std::collections::HashSet;
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use fnv_install::{EngineHome, GameInstall};

use super::super::App;

/// Upper bound on `meta.ini` and `categories.dat` reads.
const MAX_META_BYTES: u64 = 256 * 1024;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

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
/// to [`DEFAULT_CATEGORIES`] when absent or empty. Strips UTF-8 BOM if present.
pub(in crate::app) fn load_category_catalog(home: &EngineHome) -> Vec<(u32, String)> {
    let path = home.root.join("categories.dat");
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.is_file() && meta.len() <= MAX_META_BYTES {
            if let Ok(raw) = std::fs::read_to_string(&path) {
                let text = raw.strip_prefix('\u{FEFF}').unwrap_or(&raw);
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
/// other sections, keys, comments, per-line terminators, and final-newline state.
pub(in crate::app) fn apply_meta_categories(existing: &str, ids: &[u32]) -> String {
    let value = format_meta_category_value(ids);
    let new_line = format!("category={value}");
    if existing.trim().is_empty() {
        return format!("[General]\n{new_line}\n");
    }
    let has_bom = existing.starts_with('\u{FEFF}');
    let body = existing.strip_prefix('\u{FEFF}').unwrap_or(existing);
    let mut out = String::with_capacity(existing.len() + new_line.len() + 16);
    if has_bom {
        out.push('\u{FEFF}');
    }
    let mut in_general = false;
    let mut saw_general = false;
    let mut replaced = false;
    let mut general_eol: &str = "\n";

    for raw_line in body.split_inclusive('\n') {
        let (line, eol) = if let Some(stripped) = raw_line.strip_suffix("\r\n") {
            (stripped, "\r\n")
        } else if let Some(stripped) = raw_line.strip_suffix('\n') {
            (stripped, "\n")
        } else {
            (raw_line, "")
        };
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
            if in_general && !replaced {
                out.push_str(&new_line);
                out.push_str(general_eol);
                replaced = true;
            }
            in_general = rest.trim().eq_ignore_ascii_case("General");
            if in_general {
                saw_general = true;
                if !eol.is_empty() {
                    general_eol = eol;
                }
            }
            out.push_str(raw_line);
            continue;
        }
        if in_general {
            if !eol.is_empty() {
                general_eol = eol;
            }
            if let Some((k, _)) = trimmed.split_once('=') {
                if k.trim().eq_ignore_ascii_case("category") {
                    if !replaced {
                        out.push_str(&new_line);
                        out.push_str(eol);
                        replaced = true;
                    }
                    continue;
                }
            }
        }
        out.push_str(raw_line);
    }
    if !replaced {
        let had_final_nl = body.ends_with('\n');
        if !had_final_nl && !body.is_empty() {
            out.push_str(general_eol);
        }
        if !saw_general {
            out.push_str("[General]");
            out.push_str(general_eol);
        }
        out.push_str(&new_line);
        if had_final_nl {
            out.push_str(general_eol);
        }
    }
    out
}

/// Writes `[General] category=` into `<home>/mods/<mod_name>/meta.ini` atomically.
/// Refuses `--mo2` read-only instances, symlinked home/mods/mod/meta.ini paths,
/// canonical escapes outside `<home>/mods`, unreadable/corrupt/oversized `meta.ini`,
/// and `guard_write` violations.
pub(in crate::app) fn write_mod_categories(
    home: &EngineHome,
    game: Option<&GameInstall>,
    mod_name: &str,
    ids: &[u32],
    mo2_read_only: bool,
) -> Result<(), String> {
    if mo2_read_only {
        return Err("Cannot edit mod categories while running in read-only MO2 mode.".into());
    }
    let mod_name = App::one_name(mod_name)?;
    let mods_root = home.mods();
    if is_symlink(&home.root) || is_symlink(&mods_root) {
        return Err(format!("Refusing to write through symbolic link {}.", mods_root.display()));
    }
    let folder = mods_root.join(&mod_name);
    if is_symlink(&folder) {
        return Err(format!("Refusing to write through symbolic link {}.", folder.display()));
    }
    let canon_mods = std::fs::canonicalize(&mods_root).map_err(|e| format!("{}: {e}", mods_root.display()))?;
    let canon_folder = std::fs::canonicalize(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    if canon_folder.parent() != Some(canon_mods.as_path()) {
        return Err(format!("Refusing to write outside managed mods folder: {}.", folder.display()));
    }
    let path = folder.join("meta.ini");
    if is_symlink(&path) {
        return Err(format!("Refusing to write through symbolic link {}.", path.display()));
    }
    fnv_install::guard_write(&path, game).map_err(|e| e.to_string())?;
    let existing = match std::fs::metadata(&path) {
        Ok(m) => {
            if !m.is_file() {
                return Err(format!("{} is not a regular file.", path.display()));
            }
            if m.len() > MAX_META_BYTES {
                return Err(format!("{} is too large to edit safely.", path.display()));
            }
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?
        }
        Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let updated = apply_meta_categories(&existing, ids);
    let (tmp, mut file) = {
        let mut created = None;
        for _ in 0..64 {
            let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let candidate = folder.join(format!(".meta.ini.nvf-tmp-{}-{seq}", std::process::id()));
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
        created.ok_or_else(|| "Could not allocate a unique temporary file for meta.ini.".to_string())?
    };
    if let Err(e) = file.write_all(updated.as_bytes()).and_then(|()| file.flush()) {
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

    fn temp_home(tag: &str) -> (EngineHome, PathBuf) {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("nvf-m4-cat-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        (EngineHome::new(root.clone()), root)
    }

    #[test]
    fn meta_categories_preserve_crlf_and_final_newline_state() {
        let initial = "\u{FEFF}[General]\r\nmodid=12345\r\ncategory=\"4,10,\"\r\n[installedFiles]\r\nsize=1";
        assert_eq!(parse_meta_categories(initial), vec![4, 10]);

        let updated = apply_meta_categories(initial, &[4, 11, 4]);
        assert!(updated.contains("\r\n"));
        assert!(!updated.ends_with("\r\n"), "must preserve absent trailing newline");
        assert!(updated.contains("modid=12345\r\n"));
        assert!(updated.contains("[installedFiles]\r\nsize=1"));
        assert_eq!(parse_meta_categories(&updated), vec![4, 11]);

        let with_nl = "[General]\ncategory=\"4,\"\n";
        let updated_nl = apply_meta_categories(with_nl, &[]);
        assert!(updated_nl.ends_with('\n'));
        assert!(!updated_nl.contains("\r\n"));
        assert_eq!(parse_meta_categories(&updated_nl), Vec::<u32>::new());
    }

    #[test]
    fn load_category_catalog_handles_utf8_bom() {
        let (home, root) = temp_home("bom-cat");
        std::fs::write(home.root.join("categories.dat"), "\u{FEFF}1|Custom First|0\n2|Custom Second|0\n").unwrap();
        let cat = load_category_catalog(&home);
        assert_eq!(cat, vec![(1, "Custom First".to_string()), (2, "Custom Second".to_string())]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn write_mod_categories_enforces_mo2_utf8_error_and_symlink_safety() {
        let (home, root) = temp_home("write-cat");
        let mod_dir = home.mods().join("MyMod");
        std::fs::create_dir_all(&mod_dir).unwrap();

        // --mo2 read-only refusal
        assert!(write_mod_categories(&home, None, "MyMod", &[4], true).is_err());

        // Happy path
        write_mod_categories(&home, None, "MyMod", &[4, 11], false).unwrap();
        assert_eq!(read_mod_categories(&mod_dir), vec![4, 11]);

        // Invalid UTF-8 in existing meta.ini must error rather than wipe the file
        std::fs::write(mod_dir.join("meta.ini"), [0xFFu8, 0xFE, 0x00]).unwrap();
        assert!(write_mod_categories(&home, None, "MyMod", &[4], false).is_err());
        assert_eq!(std::fs::read(mod_dir.join("meta.ini")).unwrap(), vec![0xFFu8, 0xFE, 0x00]);

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let outside = root.join("outside.ini");
            let link_mod = home.mods().join("LinkedMod");
            std::fs::create_dir_all(&link_mod).unwrap();
            symlink(&outside, link_mod.join("meta.ini")).unwrap();
            assert!(write_mod_categories(&home, None, "LinkedMod", &[4], false).is_err());
            assert!(!outside.exists());

            // Symlinked <home>/mods root is also rejected
            let (home2, root2) = temp_home("write-cat-symroot");
            let ext_mods = root2.join("ext-mods");
            std::fs::create_dir_all(ext_mods.join("SubMod")).unwrap();
            symlink(&ext_mods, home2.mods()).unwrap();
            assert!(write_mod_categories(&home2, None, "SubMod", &[4], false).is_err());
            assert!(!ext_mods.join("SubMod").join("meta.ini").exists());
            let _ = std::fs::remove_dir_all(&root2);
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
