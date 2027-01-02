//! MO2-compatible opt-in profile settings (`<home>/profiles/<profile>/settings.ini`, `#7235` Wave 11b).

use super::super::*;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Read, Write};

const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) struct ProfileSettings {
    pub local_inis: bool,
    pub local_saves: bool,
}

pub(in crate::app) fn mo2_read_only() -> bool {
    mods_warning::mo2_start(fnv_install::mo2::usvfs_loaded(), std::env::args_os().skip(1))
}

fn check_not_link(path: &Path, must_exist: bool) -> Result<(), String> {
    let meta = match fs::symlink_metadata(path) {
        Err(e) if !must_exist && e.kind() == ErrorKind::NotFound => return Ok(()),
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
    Ok(())
}

fn read_bounded(path: &Path) -> Result<String, String> {
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(String::new()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let mut bytes = Vec::new();
    file.take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() > MAX_BYTES {
        return Err("Profile settings.ini exceeds 64 KiB.".into());
    }
    String::from_utf8(bytes).map_err(|_| "Profile settings.ini is not valid UTF-8.".into())
}

fn parse_bool(text: &str, key: &str) -> bool {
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
                    return v.eq_ignore_ascii_case("true") || v == "1";
                }
            }
        }
    }
    false
}

/// Reads `<profile_dir>/settings.ini` safely (defaults both flags to `false` when absent).
pub(in crate::app) fn read_profile_settings(profile_dir: &Path) -> Result<ProfileSettings, String> {
    let target = profile_dir.join("settings.ini");
    check_not_link(profile_dir, true)?;
    check_not_link(&target, false)?;
    let text = read_bounded(&target)?;
    Ok(ProfileSettings {
        local_inis: parse_bool(&text, "local_inis"),
        local_saves: parse_bool(&text, "local_saves"),
    })
}

/// Updates `[General]` `local_inis` and `local_saves` while preserving BOM, unrelated sections/keys,
/// per-line CRLF/LF terminators, and final-newline state.
fn update_ini(text: &str, s: ProfileSettings) -> String {
    let bom = if text.starts_with('\u{feff}') { "\u{feff}" } else { "" };
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let nl = if body.contains("\r\n") { "\r\n" } else { "\n" };
    let updates = [
        ("local_inis", if s.local_inis { "true" } else { "false" }),
        ("local_saves", if s.local_saves { "true" } else { "false" }),
    ];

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

/// Writes `settings.ini` inside `<home>/profiles/<profile>/` atomically.
/// Refuses `--mo2` read-only mode, profiles outside `<home>/profiles`, symlinks/reparse points,
/// invalid UTF-8, and oversized files.
pub(in crate::app) fn write_profile_settings(
    home: &EngineHome,
    profile_dir: &Path,
    game: Option<&GameInstall>,
    settings: ProfileSettings,
    mo2_ro: bool,
) -> Result<(), String> {
    if mo2_ro {
        return Err("Profile settings are read-only while Mod Organizer 2 is active.".into());
    }
    let profiles = home.root.join("profiles");
    if profile_dir.parent() != Some(profiles.as_path()) {
        return Err("Profile is outside the launcher's profiles folder.".into());
    }
    check_not_link(&home.root, true)?;
    check_not_link(&profiles, true)?;
    check_not_link(profile_dir, true)?;
    let target = profile_dir.join("settings.ini");
    check_not_link(&target, false)?;

    let canon_profiles = profiles.canonicalize().map_err(|e| format!("{}: {e}", profiles.display()))?;
    let canon_dir = profile_dir.canonicalize().map_err(|e| format!("{}: {e}", profile_dir.display()))?;
    if canon_dir.parent() != Some(canon_profiles.as_path()) {
        return Err("Profile resolves outside the launcher's profiles folder.".into());
    }
    guard_write(&target, game).map_err(|e| e.to_string())?;

    let old = read_bounded(&target)?;
    let body = update_ini(&old, settings);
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
    res.and_then(|()| fs::rename(&temp, &target)).map_err(|e| {
        let _ = fs::remove_file(&temp);
        format!("{}: {e}", target.display())
    })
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
    fn defaults_round_trip_and_preserves_ini_shape() {
        let home = scratch_home("roundtrip");
        let dir = home.root.join("profiles/Default");
        assert_eq!(read_profile_settings(&dir).unwrap(), ProfileSettings::default());

        let original = "\u{feff}[Other]\r\nx=y\n[General]\r\nfoo=bar\r\n";
        fs::write(dir.join("settings.ini"), original).unwrap();
        let s = ProfileSettings {
            local_inis: true,
            local_saves: false,
        };
        write_profile_settings(&home, &dir, None, s, false).unwrap();
        let written = fs::read_to_string(dir.join("settings.ini")).unwrap();
        assert!(written.starts_with("\u{feff}[Other]\r\nx=y\n[General]\r\nfoo=bar\r\n"));
        assert_eq!(read_profile_settings(&dir).unwrap(), s);

        let s2 = ProfileSettings {
            local_inis: false,
            local_saves: true,
        };
        write_profile_settings(&home, &dir, None, s2, false).unwrap();
        assert_eq!(read_profile_settings(&dir).unwrap(), s2);
        let _ = fs::remove_dir_all(&home.root);
    }

    #[test]
    fn refuses_mo2_outside_and_bad_input_without_truncating() {
        let home = scratch_home("guards");
        let dir = home.root.join("profiles/Default");
        assert!(write_profile_settings(&home, &dir, None, ProfileSettings::default(), true).is_err());
        let outside = home.root.join("other");
        fs::create_dir_all(&outside).unwrap();
        assert!(write_profile_settings(&home, &outside, None, ProfileSettings::default(), false).is_err());

        let target = dir.join("settings.ini");
        for bytes in [vec![0xff], vec![b'x'; MAX_BYTES + 1]] {
            fs::write(&target, &bytes).unwrap();
            assert!(write_profile_settings(&home, &dir, None, ProfileSettings::default(), false).is_err());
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
        fs::write(&target, "[General]\nlocal_inis=false\n").unwrap();

        for node in [&target, &dir, &home.root.join("profiles"), &home.root] {
            let moved = node.with_extension("orig");
            fs::rename(node, &moved).unwrap();
            symlink(&moved, node).unwrap();
            assert!(write_profile_settings(&home, &dir, None, ProfileSettings { local_inis: true, local_saves: false }, false).is_err());
            fs::remove_file(node).unwrap();
            fs::rename(moved, node).unwrap();
        }
        let _ = fs::remove_dir_all(&home.root);
    }
}
