//! Profile inputs for launch and INI tweaks.

use crate::app::App;
use fnv_install::EngineHome;
use fnv_install::mod_order::read_modlist;
use fnv_install::plugins::{mod_content_root, not_a_mod_folder, skip_plugin_dir};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

pub(in crate::app) fn dedup_archives_preserving_order(archives: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    archives
        .iter()
        .map(|entry| entry.trim())
        .filter(|name| !name.is_empty() && seen.insert(name.to_ascii_lowercase()))
        .map(str::to_owned)
        .collect()
}

/// Return false only for an absent optional node. Check the node itself before following it.
pub(in crate::app) fn check_not_link_node(
    path: &Path,
    expect_dir: bool,
    must_exist: bool,
) -> Result<bool, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(e) if !must_exist && e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    if metadata.is_symlink() {
        return Err(format!("{} is a symbolic link", path.display()));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(format!("{} is a reparse point", path.display()));
        }
    }
    if expect_dir && !metadata.is_dir() {
        return Err(format!("{} is not a directory", path.display()));
    }
    if !expect_dir && !metadata.is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    Ok(true)
}

/// Match fnv_install::plugins::mod_content_layers using the selected profile's list.
pub(in crate::app) fn mod_layers_from_modlist(mods_dir: &Path, modlist_text: &str) -> Vec<PathBuf> {
    if check_not_link_node(mods_dir, true, true).is_err() {
        return Vec::new();
    }
    let rows = read_modlist(modlist_text);
    let Ok(entries) = fs::read_dir(mods_dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if skip_plugin_dir(&name) || not_a_mod_folder(&name) {
                return None;
            }
            let path = entry.path();
            check_not_link_node(&path, true, true).ok()?;
            // A regular file named Data leaves the mod's root content in place.
            let data = path.join("Data");
            check_not_link_node(&data, true, false)
                .or_else(|_| check_not_link_node(&data, false, true))
                .ok()?;
            Some((name, path))
        })
        .collect();
    let mut layers = Vec::new();
    for row in rows.iter().filter(|row| row.on && !row.separator) {
        if let Some(index) = dirs
            .iter()
            .position(|(name, _)| name.eq_ignore_ascii_case(&row.name))
        {
            layers.push(mod_content_root(&dirs.swap_remove(index).1));
        }
    }
    dirs.retain(|(name, _)| {
        !rows
            .iter()
            .any(|row| !row.separator && row.name.eq_ignore_ascii_case(name))
    });
    dirs.sort_by_key(|(name, _)| name.to_ascii_lowercase());
    layers.extend(dirs.into_iter().map(|(_, path)| mod_content_root(&path)));
    layers
}

pub(in crate::app) fn resolve_owned_profile(
    home: &EngineHome,
    profile_pick: Option<&str>,
    profile_choices: &[(String, PathBuf)],
    mo2: bool,
) -> Option<(String, PathBuf)> {
    if mo2 {
        return None;
    }
    let pick = profile_pick?;
    let (name, dir) = profile_choices.iter().find(|(name, _)| name == pick)?;
    let profiles = home.root.join("profiles");
    if dir.parent() != Some(profiles.as_path()) || dir.file_name()? != name.as_str() {
        return None;
    }
    check_not_link_node(&home.root, true, true).ok()?;
    check_not_link_node(&profiles, true, true).ok()?;
    check_not_link_node(dir, true, true).ok()?;
    if !App::profile_is_under(dir, &profiles) {
        return None;
    }
    check_not_link_node(&dir.join("modlist.txt"), false, true).ok()?;
    Some((name.clone(), dir.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir() -> std::path::PathBuf {
        let path = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&path).unwrap();
        path
    }

    #[test]
    fn dedup_archives_keeps_order_and_drops_case_dupes() {
        let input = vec![
            "Zeta.bsa".into(),
            "Alpha.bsa".into(),
            "zeta.BSA".into(),
            "  ".into(),
            "Beta.bsa".into(),
        ];
        assert_eq!(
            dedup_archives_preserving_order(&input),
            vec!["Zeta.bsa", "Alpha.bsa", "Beta.bsa"]
        );
    }

    #[test]
    fn mod_layers_from_modlist_uses_profile_order_and_skips_off_and_separators() {
        let tmp = test_dir();
        let mods = tmp.join("mods");
        std::fs::create_dir_all(mods.join("LowMod")).unwrap();
        std::fs::write(mods.join("LowMod/Data"), b"").unwrap();
        std::fs::create_dir_all(mods.join("HighMod/Data")).unwrap();
        std::fs::create_dir_all(mods.join("OffMod")).unwrap();
        std::fs::create_dir_all(mods.join("UnlistedMod")).unwrap();
        std::fs::create_dir_all(mods.join("Core_separator")).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(mods.join("LowMod"), mods.join("Alias")).unwrap();
            std::fs::create_dir(mods.join("LinkedMod")).unwrap();
            std::os::unix::fs::symlink(mods.join("LowMod"), mods.join("LinkedMod/Data")).unwrap();
            std::fs::create_dir(mods.join("SocketMod")).unwrap();
            let _socket =
                std::os::unix::net::UnixListener::bind(mods.join("SocketMod/Data")).unwrap();
        }
        // MO2 modlist.txt is highest priority first.
        let modlist = "# This file was automatically generated by Mod Organizer.\r\n+HighMod\r\n-OffMod\r\n-Core_separator\r\n+LowMod\r\n";
        let layers = mod_layers_from_modlist(&mods, modlist);
        assert_eq!(
            layers,
            vec![
                mods.join("LowMod"),
                mods.join("HighMod/Data"),
                mods.join("UnlistedMod")
            ]
        );
        std::fs::remove_dir_all(tmp).unwrap();
    }

    #[test]
    fn resolve_owned_profile_rejects_mo2_external_and_symlink_profiles() {
        let tmp = test_dir();
        let home = fnv_install::EngineHome::new(tmp.join("home"));
        let profiles = home.root.join("profiles");
        let dir = profiles.join("TestProfile");
        std::fs::create_dir_all(&dir).unwrap();
        let resolve = |path: &std::path::Path, mo2| {
            let name = path.file_name().unwrap().to_str().unwrap();
            resolve_owned_profile(&home, Some(name), &[(name.into(), path.to_owned())], mo2)
        };
        assert_eq!(resolve(&dir, false), None);
        std::fs::write(dir.join("modlist.txt"), "").unwrap();
        assert_eq!(
            resolve(&dir, false),
            Some(("TestProfile".into(), dir.clone()))
        );
        assert_eq!(resolve(&dir, true), None);
        std::fs::write(tmp.join("modlist.txt"), "").unwrap();
        assert_eq!(resolve(&tmp, false), None);
        #[cfg(unix)]
        {
            let link = profiles.join("Alias");
            std::os::unix::fs::symlink(&dir, &link).unwrap();
            assert_eq!(resolve(&link, false), None);
            let list = dir.join("modlist.txt");
            std::fs::remove_file(&list).unwrap();
            std::os::unix::fs::symlink(tmp.join("modlist.txt"), list).unwrap();
            assert_eq!(resolve(&dir, false), None);
        }
        std::fs::remove_dir_all(tmp).unwrap();
    }
}
