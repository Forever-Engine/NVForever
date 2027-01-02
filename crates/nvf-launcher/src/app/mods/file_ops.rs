//! Mod file `.mohidden` hide/unhide and Overwrite management operations (`#7235` Wave 9a).

use super::super::*;
use std::io::{ErrorKind, Write};
use std::path::Component;

const MAX_LISTED_FILES: usize = 50_000;
const MAX_WALK_DEPTH: u8 = 16;
const MOHIDDEN_SUFFIX: &str = ".mohidden";

pub(in crate::app) fn mo2_read_only() -> bool {
    mods_warning::mo2_start(fnv_install::mo2::usvfs_loaded(), std::env::args_os().skip(1))
}

fn check_not_link(path: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(format!("Refusing to modify through link: {}", path.display()));
        }
    }
    #[cfg(not(windows))]
    {
        if meta.file_type().is_symlink() {
            return Err(format!("Refusing to modify through link: {}", path.display()));
        }
    }
    Ok(())
}

fn check_not_link_if_exists(path: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", path.display())),
        Ok(_) => check_not_link(path),
    }
}

/// Validates a relative file path (no `..`, no absolute/prefix components, no NUL).
fn validate_rel_path(rel: &str) -> Result<PathBuf, String> {
    if rel.is_empty() || rel.contains('\0') {
        return Err("Invalid relative file path.".into());
    }
    let mut out = PathBuf::new();
    for seg in rel.split(['/', '\\']) {
        if seg.is_empty() || seg == "." || seg == ".." || seg.contains(':') {
            return Err(format!("Unsafe relative path: {rel}"));
        }
        out.push(seg);
    }
    if out.as_os_str().is_empty() {
        return Err("Empty relative file path.".into());
    }
    for comp in out.components() {
        if !matches!(comp, Component::Normal(_)) {
            return Err(format!("Unsafe relative path: {rel}"));
        }
    }
    Ok(out)
}

/// True when `rel` has the `.mohidden` suffix (ASCII case-insensitive, safe on multibyte UTF-8).
pub(in crate::app) fn is_mohidden(rel: &str) -> bool {
    let b = rel.as_bytes();
    let s = MOHIDDEN_SUFFIX.as_bytes();
    b.len() > s.len() && b[b.len() - s.len()..].eq_ignore_ascii_case(s)
}

/// Computes the toggled relative path (`foo.dds` <-> `foo.dds.mohidden`).
pub(in crate::app) fn toggled_mohidden_rel(rel: &str) -> Result<String, String> {
    validate_rel_path(rel)?;
    if is_mohidden(rel) {
        Ok(rel[..rel.len() - MOHIDDEN_SUFFIX.len()].to_string())
    } else {
        Ok(format!("{rel}{MOHIDDEN_SUFFIX}"))
    }
}

fn is_meta_ini_rel(rel: &Path) -> bool {
    rel.components().count() == 1
        && rel
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("meta.ini") || n.eq_ignore_ascii_case("meta.ini.mohidden"))
}

/// Resolves a lowercased/Data-relative conflict key (e.g. `textures/a.dds`) to the exact on-disk
/// relative path inside `<home>/mods/<mod_name>/` (checking `<mod>/Data/` first, then `<mod>/`).
pub(in crate::app) fn resolve_mod_conflict_rel(
    home: &EngineHome,
    mod_name: &str,
    virtual_key: &str,
) -> Result<String, String> {
    let mod_name = App::one_name(mod_name)?;
    let rel = validate_rel_path(virtual_key)?;
    let mods_root = home.mods();
    let mod_dir = mods_root.join(&mod_name);
    check_not_link(&home.root)?;
    check_not_link(&mods_root)?;
    check_not_link(&mod_dir)?;

    let parts: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => s.to_str().map(str::to_owned),
            _ => None,
        })
        .collect();

    let mut roots: Vec<(Option<String>, PathBuf)> = Vec::new();
    if let Some(data_dir) = fnv_install::child_ci(&mod_dir, "Data") {
        if check_not_link(&data_dir).is_ok() && data_dir.is_dir() {
            if let Some(dn) = data_dir.file_name().and_then(|n| n.to_str()) {
                roots.push((Some(dn.to_string()), data_dir));
            }
        }
    }
    roots.push((None, mod_dir));

    for (prefix, base) in roots {
        let mut cur = base;
        let mut matched: Vec<String> = Vec::new();
        if let Some(p) = prefix {
            matched.push(p);
        }
        let mut ok = true;
        for seg in &parts {
            let Some(child) = fnv_install::child_ci(&cur, seg) else {
                ok = false;
                break;
            };
            if check_not_link(&child).is_err() {
                ok = false;
                break;
            }
            let Some(actual) = child.file_name().and_then(|n| n.to_str()) else {
                ok = false;
                break;
            };
            matched.push(actual.to_string());
            cur = child;
        }
        if ok && cur.is_file() {
            return Ok(matched.join("/"));
        }
    }
    Err(format!("Could not locate {virtual_key} in {mod_name}."))
}

/// Hides or unhides a single loose file inside `<home>/mods/<mod_name>/` by adding or stripping
/// the `.mohidden` suffix atomically. Refuses `--mo2` read-only mode, `meta.ini`, symlinks/reparse
/// points, canonical escapes, and destination collisions.
pub(in crate::app) fn toggle_mohidden(
    home: &EngineHome,
    game: Option<&GameInstall>,
    mod_name: &str,
    rel_path: &str,
    mo2_ro: bool,
) -> Result<String, String> {
    if mo2_ro {
        return Err("Cannot hide or unhide files in read-only MO2 mode.".into());
    }
    let mod_name = App::one_name(mod_name)?;
    let rel = validate_rel_path(rel_path)?;
    if is_meta_ini_rel(&rel) {
        return Err("meta.ini cannot be hidden.".into());
    }

    let mods_root = home.mods();
    let mod_dir = mods_root.join(&mod_name);
    check_not_link(&home.root)?;
    check_not_link(&mods_root)?;
    check_not_link(&mod_dir)?;
    if !mod_dir.is_dir() {
        return Err(format!("Mod folder not found: {mod_name}."));
    }

    let mut cur = mod_dir.clone();
    for comp in rel.components() {
        cur.push(comp);
        check_not_link(&cur)?;
    }
    if !cur.is_file() {
        return Err(format!("File not found: {rel_path}."));
    }

    let canon_dir = std::fs::canonicalize(&mod_dir).map_err(|e| format!("{}: {e}", mod_dir.display()))?;
    let canon_src = std::fs::canonicalize(&cur).map_err(|e| format!("{}: {e}", cur.display()))?;
    if !canon_src.starts_with(&canon_dir) {
        return Err("Refusing to modify file outside mod folder.".into());
    }

    let next_rel = toggled_mohidden_rel(rel_path)?;
    let next_path = mod_dir.join(validate_rel_path(&next_rel)?);
    check_not_link_if_exists(&next_path)?;
    if next_path.exists() {
        return Err(format!("Target already exists: {next_rel}."));
    }
    guard_write(&cur, game).map_err(|e| e.to_string())?;
    guard_write(&next_path, game).map_err(|e| e.to_string())?;
    std::fs::rename(&cur, &next_path).map_err(|e| format!("{}: {e}", cur.display()))?;
    Ok(next_rel)
}

/// Lists all regular loose files inside `<home>/mods/<mod_name>/`, including `.mohidden` files,
/// excluding `meta.ini` and symlinks.
pub(in crate::app) fn list_mod_files_including_hidden(home: &EngineHome, mod_name: &str) -> Result<Vec<String>, String> {
    let mod_name = App::one_name(mod_name)?;
    let mods_root = home.mods();
    let mod_dir = mods_root.join(&mod_name);
    check_not_link(&home.root)?;
    check_not_link(&mods_root)?;
    check_not_link(&mod_dir)?;
    if !mod_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    fn walk(base: &Path, dir: &Path, depth: u8, out: &mut Vec<String>) {
        if depth == 0 || out.len() >= MAX_LISTED_FILES {
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for entry in rd.flatten() {
            if out.len() >= MAX_LISTED_FILES {
                break;
            }
            let p = entry.path();
            if check_not_link(&p).is_err() {
                continue;
            }
            if p.is_dir() {
                walk(base, &p, depth - 1, out);
            } else if p.is_file() {
                if let Ok(rel) = p.strip_prefix(base) {
                    if is_meta_ini_rel(rel) {
                        continue;
                    }
                    if let Some(s) = rel.to_str() {
                        out.push(s.replace('\\', "/"));
                    }
                }
            }
        }
    }
    walk(&mod_dir, &mod_dir, MAX_WALK_DEPTH, &mut out);
    out.sort_by_key(|a| a.to_ascii_lowercase());
    Ok(out)
}

/// State for the non-blocking Hidden Files (`.mohidden`) window (`#7235` Wave 9a).
#[derive(Clone, Debug)]
pub(in crate::app) struct ModFilesWindowState {
    pub mod_name: String,
    pub filter: String,
    pub only_hidden: bool,
    pub files: Vec<String>,
    pub filtered: Vec<usize>,
    pub filtered_key: Option<(usize, String, bool)>,
}

impl ModFilesWindowState {
    pub(in crate::app) fn new(mod_name: String, files: Vec<String>) -> Self {
        Self {
            mod_name,
            filter: String::new(),
            only_hidden: false,
            files,
            filtered: Vec::new(),
            filtered_key: None,
        }
    }
}

fn is_cross_device(err: &std::io::Error) -> bool {
    if err.kind() == ErrorKind::CrossesDevices {
        return true;
    }
    #[cfg(unix)]
    {
        err.raw_os_error() == Some(18)
    }
    #[cfg(windows)]
    {
        err.raw_os_error() == Some(17)
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

/// Moves all movable files (excluding `GameRoot`) from `overwrite_dir` into an existing mod
/// `<home>/mods/<target_mod>/`. Refuses `--mo2`, `meta.ini`, destination collisions,
/// symlinks/reparse points, and unsafe paths.
pub(in crate::app) fn move_overwrite_to_existing_mod(
    home: &EngineHome,
    game: Option<&GameInstall>,
    overwrite_dir: &Path,
    target_mod: &str,
    mo2_ro: bool,
) -> Result<usize, String> {
    if mo2_ro {
        return Err("Cannot move Overwrite files in read-only MO2 mode.".into());
    }
    let target_mod = App::one_name(target_mod)?;
    let mods_root = home.mods();
    let target_dir = mods_root.join(&target_mod);
    check_not_link(&home.root)?;
    check_not_link(&mods_root)?;
    check_not_link(&target_dir)?;
    check_not_link(overwrite_dir)?;
    if !target_dir.is_dir() {
        return Err(format!("Target mod folder not found: {target_mod}."));
    }
    if !overwrite_dir.is_dir() {
        return Ok(0);
    }

    let canon_home = std::fs::canonicalize(&home.root).map_err(|e| format!("{}: {e}", home.root.display()))?;
    let canon_over = std::fs::canonicalize(overwrite_dir).map_err(|e| format!("{}: {e}", overwrite_dir.display()))?;
    let canon_target = std::fs::canonicalize(&target_dir).map_err(|e| format!("{}: {e}", target_dir.display()))?;
    if !canon_over.starts_with(&canon_home) || !canon_target.starts_with(&canon_home) {
        return Err("Refusing to move files outside launcher home.".into());
    }

    // Preflight all movable files: reject meta.ini, symlinks, and existing collisions before mutating.
    let files = overwrite_files(overwrite_dir);
    let mut plan: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (rel_str, _) in files {
        if is_overwrite_game_root_rel(&rel_str) {
            continue;
        }
        let rel = validate_rel_path(&rel_str)?;
        if is_meta_ini_rel(&rel) {
            return Err("Refusing to overwrite target mod meta.ini from Overwrite.".into());
        }
        let mut src = overwrite_dir.to_path_buf();
        for comp in rel.components() {
            src.push(comp);
            check_not_link(&src)?;
        }
        if !src.is_file() {
            continue;
        }
        let canon_src = std::fs::canonicalize(&src).map_err(|e| format!("{}: {e}", src.display()))?;
        if !canon_src.starts_with(&canon_over) {
            return Err("Refusing to move file outside Overwrite.".into());
        }
        let dst = target_dir.join(&rel);
        check_not_link_if_exists(&dst)?;
        if dst.exists() {
            return Err(format!(
                "Cannot move Overwrite into {target_mod}: destination already exists ({rel_str})."
            ));
        }
        guard_write(&src, game).map_err(|e| e.to_string())?;
        guard_write(&dst, game).map_err(|e| e.to_string())?;
        plan.push((src, dst));
    }

    let mut moved_parents = Vec::new();
    let mut moved = 0usize;
    for (src, dst) in plan {
        if let Some(parent) = dst.parent() {
            let mut walk_p = target_dir.clone();
            if let Ok(sub) = parent.strip_prefix(&target_dir) {
                for comp in sub.components() {
                    walk_p.push(comp);
                    check_not_link_if_exists(&walk_p)?;
                }
            }
            guard_write(parent, game).map_err(|e| e.to_string())?;
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
            let canon_parent = std::fs::canonicalize(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
            if !canon_parent.starts_with(&canon_target) {
                return Err("Refusing to write outside target mod folder.".into());
            }
        }
        match std::fs::rename(&src, &dst) {
            Ok(()) => {}
            Err(e) if is_cross_device(&e) => {
                let tmp = dst.with_file_name(format!(".nvf-over-{}.tmp", uuid::Uuid::new_v4()));
                guard_write(&tmp, game).map_err(|err| err.to_string())?;
                let bytes = std::fs::read(&src).map_err(|err| format!("{}: {err}", src.display()))?;
                let mut f = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&tmp)
                    .map_err(|err| format!("{}: {err}", tmp.display()))?;
                let res = f.write_all(&bytes).and_then(|()| f.sync_all());
                drop(f);
                if let Err(err) = res.and_then(|()| std::fs::rename(&tmp, &dst)) {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(format!("{}: {err} (moved {moved} file(s) before error)", dst.display()));
                }
                std::fs::remove_file(&src).map_err(|err| format!("{}: {err}", src.display()))?;
            }
            Err(e) => return Err(format!("{}: {e} (moved {moved} file(s) before error)", dst.display())),
        }
        if let Some(p) = src.parent() {
            moved_parents.push(p.to_path_buf());
        }
        moved += 1;
    }
    prune_moved_ancestors(overwrite_dir, &moved_parents, game);
    Ok(moved)
}

fn prune_moved_ancestors(overwrite_dir: &Path, parents: &[PathBuf], game: Option<&GameInstall>) {
    for start in parents {
        let mut cur = start.as_path();
        while cur != overwrite_dir && cur.starts_with(overwrite_dir) {
            if check_not_link(cur).is_err() || guard_write(cur, game).is_err() {
                break;
            }
            if cur.parent() == Some(overwrite_dir)
                && cur
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case("GameRoot"))
            {
                break;
            }
            if std::fs::remove_dir(cur).is_err() {
                break;
            }
            let Some(next) = cur.parent() else { break };
            cur = next;
        }
    }
}

/// Validates and resolves a single non-`GameRoot` Overwrite file path for deletion.
pub(in crate::app) fn resolve_overwrite_delete_target(
    home: &EngineHome,
    overwrite_dir: &Path,
    rel_path: &str,
    game: Option<&GameInstall>,
    mo2_ro: bool,
) -> Result<PathBuf, String> {
    if mo2_ro {
        return Err("Cannot delete Overwrite files in read-only MO2 mode.".into());
    }
    if is_overwrite_game_root_rel(rel_path) {
        return Err("GameRoot files in Overwrite are preserved and cannot be trashed here.".into());
    }
    check_not_link(&home.root)?;
    check_not_link(overwrite_dir)?;
    let rel = validate_rel_path(rel_path)?;
    let mut path = overwrite_dir.to_path_buf();
    for comp in rel.components() {
        path.push(comp);
        check_not_link(&path)?;
    }
    if !path.is_file() {
        return Err(format!("Overwrite file not found: {rel_path}."));
    }
    let canon_home = std::fs::canonicalize(&home.root).map_err(|e| format!("{}: {e}", home.root.display()))?;
    let canon_over = std::fs::canonicalize(overwrite_dir).map_err(|e| format!("{}: {e}", overwrite_dir.display()))?;
    let canon_file = std::fs::canonicalize(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !canon_over.starts_with(&canon_home) || !canon_file.starts_with(&canon_over) {
        return Err("Refusing to delete file outside Overwrite.".into());
    }
    guard_write(&path, game).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Moves one validated Overwrite file to the OS Trash.
pub(in crate::app) fn trash_overwrite_file(
    home: &EngineHome,
    overwrite_dir: &Path,
    rel_path: &str,
    game: Option<&GameInstall>,
    mo2_ro: bool,
) -> Result<(), String> {
    let path = resolve_overwrite_delete_target(home, overwrite_dir, rel_path, game, mo2_ro)?;
    let parent = path.parent().map(Path::to_path_buf);
    trash::delete(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    if let Some(p) = parent {
        prune_moved_ancestors(overwrite_dir, &[p], game);
    }
    Ok(())
}

/// Collects all validated non-`GameRoot` Overwrite files for Clear Overwrite.
pub(in crate::app) fn collect_clearable_overwrite_files(
    home: &EngineHome,
    overwrite_dir: &Path,
    game: Option<&GameInstall>,
    mo2_ro: bool,
) -> Result<Vec<(String, PathBuf)>, String> {
    if mo2_ro {
        return Err("Cannot clear Overwrite in read-only MO2 mode.".into());
    }
    check_not_link(&home.root)?;
    if !overwrite_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut targets = Vec::new();
    for (rel, _) in overwrite_files(overwrite_dir) {
        if is_overwrite_game_root_rel(&rel) {
            continue;
        }
        let path = resolve_overwrite_delete_target(home, overwrite_dir, &rel, game, mo2_ro)?;
        targets.push((rel, path));
    }
    Ok(targets)
}

/// Moves all non-`GameRoot` Overwrite files matching `expected_snapshot` to the OS Trash.
pub(in crate::app) fn clear_overwrite_to_trash(
    home: &EngineHome,
    overwrite_dir: &Path,
    expected_snapshot: &[String],
    game: Option<&GameInstall>,
    mo2_ro: bool,
) -> Result<usize, String> {
    let targets = collect_clearable_overwrite_files(home, overwrite_dir, game, mo2_ro)?;
    let live_names: Vec<String> = targets.iter().map(|(r, _)| r.clone()).collect();
    if live_names != expected_snapshot {
        return Err("Overwrite contents changed since confirmation; click Clear Overwrite again to reconfirm.".into());
    }
    let count = targets.len();
    if count > 0 {
        let paths: Vec<PathBuf> = targets.into_iter().map(|(_, p)| p).collect();
        let parents: Vec<PathBuf> = paths.iter().filter_map(|p| p.parent().map(Path::to_path_buf)).collect();
        trash::delete_all(&paths).map_err(|e| format!("Could not move Overwrite files to Trash: {e}"))?;
        prune_moved_ancestors(overwrite_dir, &parents, game);
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_home(tag: &str) -> EngineHome {
        let root = std::env::temp_dir().join(format!("nvf-w9a-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("mods/ModA/textures")).unwrap();
        std::fs::create_dir_all(root.join("overwrite/meshes")).unwrap();
        std::fs::create_dir_all(root.join("overwrite/GameRoot")).unwrap();
        EngineHome::new(root)
    }

    #[test]
    fn toggle_mohidden_round_trips_handles_multibyte_and_enforces_guards() {
        // Multibyte UTF-8 filename must never panic in is_mohidden
        assert!(!is_mohidden("é12345678"));
        assert!(is_mohidden("é.mohidden"));

        let home = scratch_home("mohidden");
        let file = home.mods().join("ModA/textures/A.DDS");
        std::fs::write(&file, b"dds").unwrap();
        std::fs::write(home.mods().join("ModA/meta.ini"), b"[General]\n").unwrap();

        // Case-insensitive conflict resolution finds exact on-disk path
        let resolved = resolve_mod_conflict_rel(&home, "ModA", "textures/a.dds").unwrap();
        assert_eq!(resolved, "textures/A.DDS");

        assert!(toggle_mohidden(&home, None, "ModA", "textures/A.DDS", true).is_err());
        assert!(toggle_mohidden(&home, None, "ModA", "meta.ini", false).is_err());
        assert!(toggle_mohidden(&home, None, "ModA", "../outside.dds", false).is_err());

        let hidden = toggle_mohidden(&home, None, "ModA", "textures/A.DDS", false).unwrap();
        assert_eq!(hidden, "textures/A.DDS.mohidden");
        assert!(!file.exists());

        let listed = list_mod_files_including_hidden(&home, "ModA").unwrap();
        assert_eq!(listed, vec!["textures/A.DDS.mohidden"]);

        // Collision refusal
        std::fs::write(&file, b"dup").unwrap();
        assert!(toggle_mohidden(&home, None, "ModA", "textures/A.DDS.mohidden", false).is_err());
        std::fs::remove_file(&file).unwrap();

        let unhidden = toggle_mohidden(&home, None, "ModA", "textures/A.DDS.mohidden", false).unwrap();
        assert_eq!(unhidden, "textures/A.DDS");
        assert!(file.is_file());

        #[cfg(unix)]
        {
            let ext = home.root.join("outside.dds");
            std::fs::write(&ext, b"ext").unwrap();
            std::os::unix::fs::symlink(&ext, home.mods().join("ModA/textures/link.dds")).unwrap();
            assert!(toggle_mohidden(&home, None, "ModA", "textures/link.dds", false).is_err());
            assert!(ext.is_file());
        }

        let _ = std::fs::remove_dir_all(&home.root);
    }

    #[test]
    fn move_overwrite_to_existing_mod_moves_loose_files_refuses_collisions_and_preserves_gameroot() {
        let home = scratch_home("move-over");
        let over = home.root.join("overwrite");
        std::fs::write(over.join("meshes/x.nif"), b"nif").unwrap();
        std::fs::write(over.join("GameRoot/keep.ini"), b"keep").unwrap();

        assert!(move_overwrite_to_existing_mod(&home, None, &over, "ModA", true).is_err());

        // Collision with existing file in ModA is refused before moving
        std::fs::create_dir_all(home.mods().join("ModA/meshes")).unwrap();
        std::fs::write(home.mods().join("ModA/meshes/x.nif"), b"existing").unwrap();
        assert!(move_overwrite_to_existing_mod(&home, None, &over, "ModA", false).is_err());
        assert_eq!(std::fs::read(home.mods().join("ModA/meshes/x.nif")).unwrap(), b"existing");
        std::fs::remove_file(home.mods().join("ModA/meshes/x.nif")).unwrap();

        let moved = move_overwrite_to_existing_mod(&home, None, &over, "ModA", false).unwrap();
        assert_eq!(moved, 1);
        assert_eq!(std::fs::read(home.mods().join("ModA/meshes/x.nif")).unwrap(), b"nif");
        assert!(!over.join("meshes/x.nif").exists());
        assert!(over.join("GameRoot/keep.ini").is_file());

        let _ = std::fs::remove_dir_all(&home.root);
    }

    #[test]
    fn overwrite_delete_and_clear_validation_guards_including_gameroot_and_snapshot() {
        let home = scratch_home("over-del");
        let over = home.root.join("overwrite");
        std::fs::write(over.join("meshes/y.nif"), b"nif").unwrap();
        std::fs::write(over.join("GameRoot/keep.ini"), b"keep").unwrap();

        assert!(resolve_overwrite_delete_target(&home, &over, "meshes/y.nif", None, true).is_err());
        assert!(resolve_overwrite_delete_target(&home, &over, "../outside", None, false).is_err());
        assert!(resolve_overwrite_delete_target(&home, &over, "GameRoot/keep.ini", None, false).is_err());
        assert!(resolve_overwrite_delete_target(&home, &over, "meshes/y.nif", None, false).is_ok());

        let clearable = collect_clearable_overwrite_files(&home, &over, None, false).unwrap();
        assert_eq!(clearable.len(), 1);
        assert!(clearable[0].1.ends_with("y.nif"));
        assert!(collect_clearable_overwrite_files(&home, &over, None, true).is_err());

        // Mismatched snapshot refuses clear
        assert!(clear_overwrite_to_trash(&home, &over, &["meshes/other.nif".into()], None, false).is_err());

        let _ = std::fs::remove_dir_all(&home.root);
    }
}
