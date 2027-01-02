//! MO2-compatible opt-in profile settings (`<home>/profiles/<profile>/settings.ini`, `#7235` Wave 11b).
//!
//! Uses MO2 / `fnv-install` exact keys: `LocalSettings` and `LocalSaves` under `[General]`,
//! matching `fnv_install::mo2::Mo2Profile::{local_settings, local_saves}` absent-key defaults.

use super::super::*;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Read, Write};

const MAX_BYTES: usize = 64 * 1024;
pub(in crate::app) const KEY_LOCAL_SETTINGS: &str = "LocalSettings";
pub(in crate::app) const KEY_LOCAL_SAVES: &str = "LocalSaves";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) struct ProfileSettings {
    pub local_settings: bool,
    pub local_saves: bool,
}

pub(in crate::app) fn mo2_read_only() -> bool {
    mods_warning::mo2_start(fnv_install::mo2::usvfs_loaded(), std::env::args_os().skip(1))
}

fn check_node(path: &Path, expect_dir: bool, must_exist: bool) -> Result<bool, String> {
    let meta = match fs::symlink_metadata(path) {
        Err(e) if !must_exist && e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("{}: {e}", path.display())),
        Ok(m) => m,
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(format!("Refusing linked profile path: {}", path.display()));
        }
    }
    #[cfg(not(windows))]
    {
        if meta.file_type().is_symlink() {
            return Err(format!("Refusing linked profile path: {}", path.display()));
        }
    }
    if expect_dir && !meta.is_dir() {
        return Err(format!("Expected directory: {}", path.display()));
    }
    if !expect_dir && !meta.is_file() {
        return Err(format!("Expected regular file: {}", path.display()));
    }
    Ok(true)
}

fn read_bounded(path: &Path) -> Result<String, String> {
    if !check_node(path, false, false)? {
        return Ok(String::new());
    }
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(String::new()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let meta = file.metadata().map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("Expected regular file: {}", path.display()));
    }
    let mut bytes = Vec::new();
    file.take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() > MAX_BYTES {
        return Err("Profile settings.ini exceeds 64 KiB.".into());
    }
    String::from_utf8(bytes).map_err(|_| "Profile settings.ini is not valid UTF-8.".into())
}

fn parse_bool_opt(text: &str, key: &str) -> Option<bool> {
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut in_general = false;
    for line in body.lines() {
        let s = line.trim();
        if s.starts_with('[') && s.ends_with(']') {
            in_general = s[1..s.len() - 1].trim().eq_ignore_ascii_case("General");
        } else if in_general {
            if let Some((k, v)) = s.split_once('=') {
                if k.trim().eq_ignore_ascii_case(key) {
                    let v = v.trim();
                    return Some(v.eq_ignore_ascii_case("true") || v == "1");
                }
            }
        }
    }
    None
}

fn has_profile_fallout_ini(profile_dir: &Path) -> bool {
    fnv_install::child_ci(profile_dir, "Fallout.ini").is_some_and(|p| check_node(&p, false, true).is_ok())
}

fn has_profile_saves_dir(profile_dir: &Path) -> bool {
    check_node(&profile_dir.join("saves"), true, true).is_ok()
}

/// Reads `<profile_dir>/settings.ini` safely, matching `fnv_install::mo2::Mo2Profile` absent-key defaults.
pub(in crate::app) fn read_profile_settings(profile_dir: &Path) -> Result<ProfileSettings, String> {
    check_node(profile_dir, true, true)?;
    let target = profile_dir.join("settings.ini");
    let text = read_bounded(&target)?;
    Ok(ProfileSettings {
        local_settings: parse_bool_opt(&text, KEY_LOCAL_SETTINGS).unwrap_or_else(|| has_profile_fallout_ini(profile_dir)),
        local_saves: parse_bool_opt(&text, KEY_LOCAL_SAVES).unwrap_or_else(|| has_profile_saves_dir(profile_dir)),
    })
}

/// Updates specific `[General]` keys while preserving BOM, unrelated sections/keys,
/// per-line CRLF/LF terminators, and final-newline state.
fn update_ini_keys(text: &str, updates: &[(&str, &str)]) -> String {
    let bom = if text.starts_with('\u{feff}') { "\u{feff}" } else { "" };
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let nl = if body.contains("\r\n") { "\r\n" } else { "\n" };

    let mut out = String::from(bom);
    let mut in_general = false;
    let mut insert_at = None;
    let mut missing: Vec<(&str, &str)> = updates.to_vec();

    for line in body.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_general = trimmed[1..trimmed.len() - 1].trim().eq_ignore_ascii_case("General");
        } else if in_general {
            if let Some((k, _)) = line.split_once('=') {
                let kt = k.trim();
                if let Some((_, val)) = updates.iter().find(|(field, _)| kt.eq_ignore_ascii_case(field)) {
                    missing.retain(|(field, _)| !kt.eq_ignore_ascii_case(field));
                    let eq = line.find('=').unwrap();
                    let ending = &line[line.trim_end_matches(['\r', '\n']).len()..];
                    out.push_str(&line[..=eq]);
                    out.push_str(val);
                    out.push_str(ending);
                    insert_at = Some(out.len());
                    continue;
                }
            }
        }
        out.push_str(line);
        if in_general {
            insert_at = Some(out.len());
        }
    }

    if !missing.is_empty() {
        let pos = insert_at.unwrap_or(out.len());
        let mut block = String::new();
        if pos > bom.len() && !out[..pos].ends_with('\n') {
            block.push_str(nl);
        }
        if insert_at.is_none() {
            block.push_str("[General]");
            block.push_str(nl);
        }
        for (k, v) in missing {
            block.push_str(&format!("{k}={v}{nl}"));
        }
        if pos == out.len() && !body.is_empty() && !body.ends_with('\n') {
            block.truncate(block.len() - nl.len());
        }
        out.insert_str(pos, &block);
    }
    out
}

/// Atomically updates one or both `[General]` keys in `<home>/profiles/<profile>/settings.ini`.
pub(in crate::app) fn write_profile_setting_keys(
    home: &EngineHome,
    profile_dir: &Path,
    game: Option<&GameInstall>,
    updates: &[(&str, bool)],
    mo2_ro: bool,
) -> Result<(), String> {
    if mo2_ro {
        return Err("Profile settings are read-only while Mod Organizer 2 is active.".into());
    }
    let profiles = home.root.join("profiles");
    if profile_dir.parent() != Some(profiles.as_path()) {
        return Err("Profile is outside the launcher's profiles folder.".into());
    }
    check_node(&home.root, true, true)?;
    check_node(&profiles, true, true)?;
    check_node(profile_dir, true, true)?;
    let target = profile_dir.join("settings.ini");
    check_node(&target, false, false)?;

    let canon_profiles = profiles.canonicalize().map_err(|e| format!("{}: {e}", profiles.display()))?;
    let canon_dir = profile_dir.canonicalize().map_err(|e| format!("{}: {e}", profile_dir.display()))?;
    if canon_dir.parent() != Some(canon_profiles.as_path()) {
        return Err("Profile resolves outside the launcher's profiles folder.".into());
    }
    guard_write(&target, game).map_err(|e| e.to_string())?;

    let old = read_bounded(&target)?;
    let str_updates: Vec<(&str, &str)> = updates
        .iter()
        .map(|(k, v)| (*k, if *v { "true" } else { "false" }))
        .collect();
    let body = update_ini_keys(&old, &str_updates);
    if body.len() > MAX_BYTES {
        return Err("Updated settings.ini exceeds 64 KiB.".into());
    }
    let temp = profile_dir.join(format!(".settings.ini.{}.tmp", uuid::Uuid::new_v4()));
    guard_write(&temp, game).map_err(|e| e.to_string())?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|e| format!("{}: {e}", temp.display()))?;
    let res = file.write_all(body.as_bytes()).and_then(|()| file.sync_all());
    drop(file);
    // Re-verify profile dir and target before rename.
    check_node(profile_dir, true, true)?;
    check_node(&target, false, false)?;
    res.and_then(|()| fs::rename(&temp, &target)).map_err(|e| {
        let _ = fs::remove_file(&temp);
        format!("{}: {e}", target.display())
    })
}

/// Copies validated `LocalSettings` / `LocalSaves` preferences into a newly duplicated profile.
pub(in crate::app) fn copy_profile_settings(from: &Path, to: &Path) -> Result<(), String> {
    let src = from.join("settings.ini");
    if !check_node(&src, false, false)? {
        return Ok(());
    }
    let settings = read_profile_settings(from)?;
    let body = update_ini_keys(
        "",
        &[
            (KEY_LOCAL_SETTINGS, if settings.local_settings { "true" } else { "false" }),
            (KEY_LOCAL_SAVES, if settings.local_saves { "true" } else { "false" }),
        ],
    );
    fs::write(to.join("settings.ini"), body).map_err(|e| format!("{}: {e}", to.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_home(tag: &str) -> EngineHome {
        let root = std::env::temp_dir().join(format!("nvf-w11b-{tag}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("profiles/Default")).unwrap();
        EngineHome::new(root)
    }

    #[test]
    fn defaults_match_fnv_install_and_single_key_update_preserves_ini() {
        let home = scratch_home("roundtrip");
        let dir = home.root.join("profiles/Default");
        assert_eq!(read_profile_settings(&dir).unwrap(), ProfileSettings::default());

        // Absent-key defaults match fnv-install: saves/ dir -> local_saves=true; Fallout.ini -> local_settings=true
        fs::create_dir_all(dir.join("saves")).unwrap();
        assert!(read_profile_settings(&dir).unwrap().local_saves);
        fs::write(dir.join("Fallout.ini"), "[General]\n").unwrap();
        assert!(read_profile_settings(&dir).unwrap().local_settings);

        let original = "\u{feff}[Other]\r\nx=y\n[General]\r\nfoo=bar\r\n";
        fs::write(dir.join("settings.ini"), original).unwrap();
        write_profile_setting_keys(&home, &dir, None, &[(KEY_LOCAL_SETTINGS, false)], false).unwrap();
        let written = fs::read_to_string(dir.join("settings.ini")).unwrap();
        assert!(written.starts_with("\u{feff}[Other]\r\nx=y\n[General]\r\nfoo=bar\r\n"));
        assert!(written.contains("LocalSettings=false"));
        assert!(!written.contains("LocalSaves="));
        assert!(!read_profile_settings(&dir).unwrap().local_settings);
        assert!(read_profile_settings(&dir).unwrap().local_saves);

        write_profile_setting_keys(&home, &dir, None, &[(KEY_LOCAL_SAVES, false)], false).unwrap();
        assert!(!read_profile_settings(&dir).unwrap().local_saves);
        let _ = fs::remove_dir_all(&home.root);
    }

    #[test]
    fn refuses_mo2_outside_and_bad_input_without_truncating() {
        let home = scratch_home("guards");
        let dir = home.root.join("profiles/Default");
        assert!(write_profile_setting_keys(&home, &dir, None, &[(KEY_LOCAL_SETTINGS, true)], true).is_err());
        let outside = home.root.join("other");
        fs::create_dir_all(&outside).unwrap();
        assert!(write_profile_setting_keys(&home, &outside, None, &[(KEY_LOCAL_SETTINGS, true)], false).is_err());

        let target = dir.join("settings.ini");
        for bytes in [vec![0xff], vec![b'x'; MAX_BYTES + 1]] {
            fs::write(&target, &bytes).unwrap();
            assert!(write_profile_setting_keys(&home, &dir, None, &[(KEY_LOCAL_SETTINGS, true)], false).is_err());
            assert_eq!(fs::read(&target).unwrap(), bytes);
        }
        let _ = fs::remove_dir_all(&home.root);
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlinks_at_each_level() {
        use std::os::unix::fs::symlink;
        let home = scratch_home("links");
        let dir = home.root.join("profiles/Default");
        let target = dir.join("settings.ini");
        fs::write(&target, "[General]\nLocalSettings=false\n").unwrap();

        for node in [&target, &dir, &home.root.join("profiles"), &home.root] {
            let moved = node.with_extension("orig");
            fs::rename(node, &moved).unwrap();
            symlink(&moved, node).unwrap();
            assert!(write_profile_setting_keys(&home, &dir, None, &[(KEY_LOCAL_SETTINGS, true)], false).is_err());
            fs::remove_file(node).unwrap();
            fs::rename(moved, node).unwrap();
        }
        let _ = fs::remove_dir_all(&home.root);
    }
}
