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

pub(in crate::app) fn check_atomic_target(
    path: &Path,
    game: Option<&fnv_install::GameInstall>,
) -> Result<(), String> {
    let parent = path.parent().ok_or("Missing parent folder")?;
    check_not_link_node(parent, true, true)?;
    check_not_link_node(path, false, false)?;
    fnv_install::guard_write(path, game).map_err(|e| e.to_string())?;
    // Refuse a redirected sibling left by the old writer. Never open or remove it.
    let mut legacy = path.as_os_str().to_owned();
    legacy.push(".tmp");
    check_not_link_node(Path::new(&legacy), false, false)?;
    Ok(())
}

pub(in crate::app) fn write_file_atomic(
    path: &Path,
    body: &[u8],
    game: Option<&fnv_install::GameInstall>,
) -> Result<(), String> {
    use std::io::{ErrorKind, Write};

    check_atomic_target(path, game)?;
    let parent = path.parent().ok_or("Missing parent folder")?;
    for _ in 0..8 {
        let tmp = parent.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
        let mut file = match fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", tmp.display())),
        };
        let result = file.write_all(body).and_then(|()| file.sync_all());
        drop(file);
        if let Err(e) = result.and_then(|()| fs::rename(&tmp, path)) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("{}: {e}", path.display()));
        }
        return Ok(());
    }
    Err(format!("Could not create a temporary file beside {}", path.display()))
}

pub(in crate::app) fn read_profile_file(dir: &Path, name: &str) -> Result<String, String> {
    check_not_link_node(dir, true, true)?;
    let path = dir.join(name);
    if !check_not_link_node(&path, false, false)? {
        return Ok(String::new());
    }
    fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))
}

pub(in crate::app) fn mo2_read_only() -> bool {
    crate::app::mods_warning::mo2_start(fnv_install::mo2::usvfs_loaded(), std::env::args_os().skip(1))
}

pub(in crate::app) type ProfileLaunchPlan = (Option<(String, PathBuf)>, Vec<PathBuf>, Vec<String>);

pub(in crate::app) fn profile_launch_plan(
    home: &EngineHome,
    profile_pick: Option<&str>,
    profile_choices: &[(String, PathBuf)],
    mo2: bool,
) -> ProfileLaunchPlan {
    if let Some((name, dir)) = resolve_owned_profile(home, profile_pick, profile_choices, mo2) {
        if let Ok(text) = fs::read_to_string(dir.join("modlist.txt")) {
            let layers = mod_layers_from_modlist(&home.mods(), &text);
            let args = vec!["--profile".into(), name.clone()];
            return (Some((name, dir)), layers, args);
        }
    }
    (None, fnv_install::plugins::mod_content_layers(&home.mods()), Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir() -> std::path::PathBuf {
        let path = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&path).unwrap();
        path
    }

    fn launch_home() -> EngineHome {
        let home = EngineHome::new(test_dir());
        let dir = home.root.join("profiles/MyProfile");
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(home.mods().join("OldMod")).unwrap();
        fs::create_dir_all(home.mods().join("ProfileMod")).unwrap();
        fs::write(home.root.join("mod-order.txt"), "+OldMod\n-ProfileMod\n").unwrap();
        fs::write(dir.join("modlist.txt"), "-OldMod\n+ProfileMod\n").unwrap();
        home
    }

    #[test]
    fn profile_launch_plan_uses_profile_modlist_even_when_home_mod_order_differs() {
        let home = launch_home();
        let dir = home.root.join("profiles/MyProfile");
        let choices = [("MyProfile".into(), dir.clone())];
        let (owned, layers, extra) = profile_launch_plan(&home, Some("MyProfile"), &choices, false);
        assert_eq!(owned, Some(("MyProfile".into(), dir)));
        assert_eq!(layers, [home.mods().join("ProfileMod")]);
        assert_eq!(extra, ["--profile", "MyProfile"]);
        fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn profile_launch_plan_omits_profile_and_uses_home_when_mo2_or_none() {
        let home = launch_home();
        let choices = [("MyProfile".into(), home.root.join("profiles/MyProfile"))];
        for (pick, mo2) in [(Some("MyProfile"), true), (None, false)] {
            assert_eq!(
                profile_launch_plan(&home, pick, &choices, mo2),
                (None, vec![home.mods().join("OldMod")], vec![])
            );
        }
        fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn profile_extra_args_counted_by_windows_command_line_check() {
        use crate::launch::{WINDOWS_COMMAND_LINE_MAX, check_command_line, command_line_units};
        let home = launch_home();
        let choices = [("MyProfile".into(), home.root.join("profiles/MyProfile"))];
        let (_, layers, extra) = profile_launch_plan(&home, Some("MyProfile"), &choices, false);
        let exe = Path::new("test.exe");
        let mut args = crate::launch::Start::MainMenu.args();
        args.push(String::new());
        let padding = WINDOWS_COMMAND_LINE_MAX - command_line_units(exe, &args, &layers);
        args.last_mut().unwrap().push_str(&"x".repeat(padding));
        let baseline = command_line_units(exe, &args, &layers);
        assert_eq!(baseline, 32_767);
        check_command_line(exe, &args, &layers, true).unwrap();
        args.extend(extra);
        let units = |s: &str| s.encode_utf16().count() + 3;
        assert_eq!(command_line_units(exe, &args, &layers), baseline + units("--profile") + units("MyProfile"));
        assert!(check_command_line(exe, &args, &layers, true).is_err());
        fs::remove_dir_all(home.root).unwrap();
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
