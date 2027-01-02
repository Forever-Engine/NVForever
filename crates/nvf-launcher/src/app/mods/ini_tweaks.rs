//! Profile inputs for launch and INI tweaks.
//!
//! [documented: docs/spec-notes/mod-organizer-profile.md, "The profile's INI files"]
//! Enabled mods contribute tweaks to the profile's merged initweaks.ini.
//! [design] Store [General] iniTweaks in each mod's meta.ini as a JSON array of
//! filename strings. Treat a legacy bare value as one filename, including commas.

use crate::app::App;
use crate::theme;
use eframe::egui;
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
pub(in crate::app) fn mod_layers_from_modlist(mods_dir: &Path, modlist_text: &str) -> Result<Vec<PathBuf>, String> {
    Ok(ordered_mod_roots_from_modlist(mods_dir, modlist_text)?
        .iter()
        .map(|root| mod_content_root(root))
        .collect())
}

fn mod_directories(mods_dir: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    if !check_not_link_node(mods_dir, true, false)? {
        return Ok(Vec::new());
    }
    let mut dirs = Vec::new();
    let mut seen = HashSet::new();
    for entry in fs::read_dir(mods_dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let Ok(name) = entry.file_name().into_string() else { continue };
        if skip_plugin_dir(&name) || not_a_mod_folder(&name) {
            continue;
        }
        let path = entry.path();
        if check_not_link_node(&path, true, true).is_err() {
            continue;
        }
        if !seen.insert(name.to_ascii_lowercase()) {
            return Err(format!("Ambiguous mod folder: {name}"));
        }
        // A regular file named Data leaves the mod's root content in place.
        let data = path.join("Data");
        if check_not_link_node(&data, true, false)
            .or_else(|_| check_not_link_node(&data, false, true))
            .is_ok()
        {
            dirs.push((name, path));
        }
    }
    Ok(dirs)
}

fn ordered_mod_roots_from_modlist(mods_dir: &Path, modlist_text: &str) -> Result<Vec<PathBuf>, String> {
    let rows = read_modlist(modlist_text);
    let mut dirs = mod_directories(mods_dir)?;
    let mut layers = Vec::new();
    for row in rows.iter().filter(|row| row.on && !row.separator) {
        if let Some(index) = dirs
            .iter()
            .position(|(name, _)| name.eq_ignore_ascii_case(&row.name))
        {
            layers.push(dirs.swap_remove(index).1);
        }
    }
    dirs.retain(|(name, _)| {
        !rows
            .iter()
            .any(|row| !row.separator && row.name.eq_ignore_ascii_case(name))
    });
    dirs.sort_by_key(|(name, _)| name.to_ascii_lowercase());
    layers.extend(dirs.into_iter().map(|(_, path)| path));
    Ok(layers)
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
) -> Result<ProfileLaunchPlan, String> {
    if let Some((name, dir)) = resolve_owned_profile(home, profile_pick, profile_choices, mo2) {
        let text = read_profile_file(&dir, "modlist.txt")?;
        let layers = mod_layers_from_modlist(&home.mods(), &text)?;
        let args = vec!["--profile".into(), name.clone()];
        return Ok((Some((name, dir)), layers, args));
    }
    Ok((None, fnv_install::plugins::mod_content_layers(&home.mods()), Vec::new()))
}

pub(in crate::app) const MAX_TWEAK_BYTES: usize = 64 * 1024;
pub(in crate::app) const MAX_TWEAKS_PER_MOD: usize = 128;

#[derive(Debug)]
pub(in crate::app) struct ModIniTweak {
    pub filename: String,
    pub path: PathBuf,
    pub size: u64,
}

fn tweak_dir(mod_dir: &Path) -> Result<Option<PathBuf>, String> {
    check_not_link_node(mod_dir, true, true)?;
    let mut found = None;
    for entry in fs::read_dir(mod_dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if entry.file_name().eq_ignore_ascii_case("INI Tweaks") {
            check_not_link_node(&entry.path(), true, true)?;
            if found.replace(entry.path()).is_some() {
                return Err("Multiple INI Tweaks folders".into());
            }
        }
    }
    Ok(found)
}

fn valid_tweak_name(name: &str) -> bool {
    name.trim() == name
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_control)
        && Path::new(name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ini"))
}

pub(in crate::app) fn discover_mod_ini_tweaks(mod_dir: &Path) -> Result<Vec<ModIniTweak>, String> {
    let mut tweaks = Vec::new();
    let Some(dir) = tweak_dir(mod_dir)? else {
        return Ok(tweaks);
    };
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("ini"))
            || !entry.file_type().map_err(|e| e.to_string())?.is_file()
        {
            continue;
        }
        check_not_link_node(&path, false, true)?;
        let filename = entry
            .file_name()
            .into_string()
            .map_err(|_| "Invalid UTF-8 tweak name")?;
        if !valid_tweak_name(&filename) {
            return Err(format!("Invalid INI tweak name: {filename}"));
        }
        if tweaks.len() == MAX_TWEAKS_PER_MOD {
            return Err(format!("More than {MAX_TWEAKS_PER_MOD} INI tweaks"));
        }
        let size = entry.metadata().map_err(|e| e.to_string())?.len();
        tweaks.push(ModIniTweak { filename, path, size });
    }
    tweaks.sort_by_cached_key(|t| t.filename.to_ascii_lowercase());
    Ok(tweaks)
}

pub(in crate::app) fn read_tweak_file_bounded(path: &Path) -> Result<String, String> {
    use std::io::Read;

    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        check_not_link_node(parent, true, true)?;
    }
    check_not_link_node(path, false, true)?;
    let file = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    let mut text = String::new();
    file.take((MAX_TWEAK_BYTES + 1) as u64)
        .read_to_string(&mut text)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if text.len() > MAX_TWEAK_BYTES {
        return Err(format!("{} exceeds {MAX_TWEAK_BYTES} bytes", path.display()));
    }
    Ok(text)
}

// The target may be new. Resolve the closest existing ancestor too, so an
// alias above the launcher home cannot hide the original documents directory.
fn check_tweak_destination(path: &Path) -> Result<(), String> {
    if App::under_original_documents(path)
        || super::resolve_existing(path).as_deref().is_some_and(App::under_original_documents)
    {
        return Err("Cannot edit INI tweaks in the original game's documents.".into());
    }
    Ok(())
}

fn write_mod_ini(path: &Path, text: &str, game_root: Option<&Path>) -> Result<(), String> {
    check_tweak_destination(path)?;
    if text.len() > MAX_TWEAK_BYTES {
        return Err(format!("{} exceeds {MAX_TWEAK_BYTES} bytes", path.display()));
    }
    if game_root.is_some_and(|root| fnv_install::is_within(path, root)) {
        return Err("Cannot edit files inside the original game install".into());
    }
    write_file_atomic(path, text.as_bytes(), None)
}

pub(in crate::app) fn write_tweak_file_atomic(
    mod_dir: &Path,
    filename: &str,
    text: &str,
    game_root: Option<&Path>,
    mo2: bool,
) -> Result<(), String> {
    if mo2 {
        return Err("INI tweaks are read-only under MO2".into());
    }
    if !valid_tweak_name(filename) {
        return Err("Invalid INI tweak filename".into());
    }
    let dir = tweak_dir(mod_dir)?.ok_or("Missing INI Tweaks folder")?;
    let path = dir.join(filename);
    check_not_link_node(&path, false, true)?;
    write_mod_ini(&path, text, game_root)
}

fn read_meta(mod_dir: &Path) -> Result<String, String> {
    check_not_link_node(mod_dir, true, true)?;
    let path = mod_dir.join("meta.ini");
    if !check_not_link_node(&path, false, false)? {
        return Ok(String::new());
    }
    read_tweak_file_bounded(&path)
}

fn dedup_tweak_names(names: &[String]) -> Vec<&str> {
    let mut seen = HashSet::new();
    names.iter().map(String::as_str).filter(|name| seen.insert(*name)).collect()
}

pub(in crate::app) fn read_enabled_tweaks(mod_dir: &Path) -> Result<Vec<String>, String> {
    let meta = read_meta(mod_dir)?;
    let value = fnv_install::ini_get(meta.trim_start_matches('\u{feff}'), "General", "iniTweaks").unwrap_or_default();
    let value = value.trim();
    // A bare filename can start with '[' too, e.g. [Patch].ini.
    if valid_tweak_name(value) {
        return Ok(vec![value.to_owned()]);
    }
    if !value.starts_with('[') {
        return Ok(Vec::new());
    }
    let names = serde_json::from_str::<Vec<String>>(value).unwrap_or_default();
    Ok(dedup_tweak_names(&names)
        .into_iter()
        .filter(|name| valid_tweak_name(name))
        .take(MAX_TWEAKS_PER_MOD)
        .map(str::to_owned)
        .collect())
}

pub(in crate::app) fn write_enabled_tweaks(
    mod_dir: &Path,
    enabled: &[String],
    game_root: Option<&Path>,
    mo2: bool,
) -> Result<(), String> {
    if mo2 {
        return Err("INI tweaks are read-only under MO2".into());
    }
    let deduped = dedup_tweak_names(enabled);
    if deduped.len() > MAX_TWEAKS_PER_MOD || deduped.iter().any(|name| !valid_tweak_name(name)) {
        return Err("Invalid INI tweak selection".into());
    }
    let value = serde_json::to_string(&deduped).map_err(|e| e.to_string())?;
    let meta = read_meta(mod_dir)?;
    let body = meta.trim_start_matches('\u{feff}');
    let bom = &meta[..meta.len() - body.len()];
    let mut updated = fnv_install::ini_set(body, "General", "iniTweaks", &value);
    if body.contains("\r\n") {
        updated = updated.replace('\n', "\r\n");
    }
    updated.insert_str(0, bom);
    write_mod_ini(&mod_dir.join("meta.ini"), &updated, game_root)
}

pub(in crate::app) const GENERATED_HEADER: &str =
    "# Generated by NVForever from enabled mod INI Tweaks";

#[derive(Debug, PartialEq, Eq)]
pub(in crate::app) enum InitweaksSyncOutcome {
    Written,
    KeptHandEdited,
    NeedsConfirmHandEdited,
    Skipped,
}

/// [documented: fnv_install::mo2::Layout::local_settings]
pub(in crate::app) fn profile_local_settings(profile_dir: &Path) -> bool {
    let settings = read_profile_file(profile_dir, "settings.ini").unwrap_or_default();
    match fnv_install::ini_get(
        settings.trim_start_matches('\u{feff}'),
        "General",
        "LocalSettings",
    ) {
        Some(value) => matches!(value.to_ascii_lowercase().as_str(), "true" | "1" | "yes"),
        None => {
            let Ok(entries) = fs::read_dir(profile_dir) else { return false };
            let mut matches = entries.flatten().filter(|entry| entry.file_name().eq_ignore_ascii_case("Fallout.ini"));
            matches.next().is_some_and(|entry| {
                matches.next().is_none() && check_not_link_node(&entry.path(), false, true).is_ok()
            })
        }
    }
}

pub(in crate::app) fn merge_ini_tweaks(
    mod_tweaks: &[(String, String)],
    local_settings: bool,
) -> String {
    // Borrow the first spelling and the last value, keeping both encounter orders.
    struct Section<'a> {
        name: &'a str,
        keys: Vec<(&'a str, &'a str)>,
    }

    fn section<'a, 's>(sections: &'s mut Vec<Section<'a>>, name: &'a str) -> &'s mut Section<'a> {
        let index = sections.iter().position(|s| s.name.eq_ignore_ascii_case(name)).unwrap_or_else(|| {
            sections.push(Section { name, keys: Vec::new() });
            sections.len() - 1
        });
        &mut sections[index]
    }

    let mut sections = Vec::new();
    for (_, text) in mod_tweaks {
        let mut current = None;
        for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
            if line.is_empty() || line.starts_with([';', '#']) {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                let name = name.trim();
                current = (!name.is_empty()).then(|| section(&mut sections, name));
                continue;
            }
            let (Some(group), Some((key, value))) = (current.as_deref_mut(), line.split_once('=')) else {
                continue;
            };
            let key = key.trim();
            if let Some((_, old)) = group.keys.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
                *old = value.trim();
            } else if !key.is_empty() {
                group.keys.push((key, value.trim()));
            }
        }
    }
    if local_settings {
        let archive = section(&mut sections, "Archive");
        if !archive.keys.iter().any(|(k, _)| k.eq_ignore_ascii_case("bInvalidateOlderFiles")) {
            archive.keys.push(("bInvalidateOlderFiles", "1"));
        }
    }
    let mut output = format!("{GENERATED_HEADER}\n");
    for Section { name, keys } in sections {
        output.push_str(&format!("[{name}]\n"));
        for (key, value) in keys {
            output.push_str(&format!("{key}={value}\n"));
        }
    }
    output
}

fn is_hand_edited(path: &Path) -> std::io::Result<bool> {
    use std::io::Read;

    const LIMIT: usize = 4096;
    let file = fs::File::open(path)?;
    if !file.metadata()?.is_file() {
        return Ok(true);
    }
    // One extra byte distinguishes a header ending at EOF from a truncated line.
    let mut buf = Vec::new();
    file.take((LIMIT + 1) as u64).read_to_end(&mut buf)?;
    let truncated = buf.len() > LIMIT;
    let prefix = &buf[..buf.len().min(LIMIT)];
    let prefix = prefix.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(prefix);
    for line in prefix.split_inclusive(|&byte| byte == b'\n') {
        let line = match line.strip_suffix(b"\n") {
            Some(line) => line.strip_suffix(b"\r").unwrap_or(line),
            None if truncated => return Ok(true),
            None => line,
        };
        let Ok(text) = std::str::from_utf8(line) else {
            return Ok(true);
        };
        if !text.trim().is_empty() {
            return Ok(text != GENERATED_HEADER);
        }
    }
    Ok(true)
}

pub(in crate::app) fn sync_profile_initweaks(
    profile_dir: &Path,
    enabled_mod_dirs: &[PathBuf],
    game_root: Option<&Path>,
    mo2: bool,
    force_overwrite_hand_edited: bool,
) -> Result<InitweaksSyncOutcome, String> {
    use InitweaksSyncOutcome::*;

    if mo2 {
        return Ok(Skipped);
    }
    check_not_link_node(profile_dir, true, true)?;
    check_tweak_destination(profile_dir)?;
    let local_settings = profile_local_settings(profile_dir);
    let mut tweaks = Vec::new();
    for dir in enabled_mod_dirs {
        let enabled = read_enabled_tweaks(dir)?;
        if enabled.is_empty() {
            continue;
        }
        // Discovery already orders filenames within this priority layer.
        for tweak in discover_mod_ini_tweaks(dir)? {
            if enabled.contains(&tweak.filename) {
                tweaks.push((tweak.filename, read_tweak_file_bounded(&tweak.path)?));
            }
        }
    }
    let path = profile_dir.join("initweaks.ini");
    let hand_edited = check_not_link_node(&path, false, false)?
        && is_hand_edited(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let has_tweaks = !tweaks.is_empty();
    if hand_edited && !force_overwrite_hand_edited {
        return Ok(if has_tweaks { NeedsConfirmHandEdited } else { KeptHandEdited });
    }
    if !hand_edited && !local_settings && !has_tweaks {
        return Ok(Skipped);
    }
    if game_root.is_some_and(|root| fnv_install::is_within(&path, root)) {
        return Err("Cannot edit files inside the original game install".into());
    }
    let game = game_root
        .map(fnv_install::GameInstall::open)
        .transpose()
        .map_err(|e| e.to_string())?;
    let merged = merge_ini_tweaks(&tweaks, local_settings);
    write_file_atomic(&path, merged.as_bytes(), game.as_ref())?;
    Ok(Written)
}

pub(in crate::app) struct IniTweaksWindowState {
    name: String,
    files: Vec<ModIniTweak>,
    enabled: Vec<String>,
    selected: Option<usize>,
    saved: String,
    text: String,
    error: Option<String>,
    confirm_close: bool,
}

impl IniTweaksWindowState {
    fn dirty(&self) -> bool {
        self.text != self.saved
    }

    fn request_close(&mut self) -> bool {
        self.confirm_close = self.dirty();
        !self.confirm_close
    }

    fn cancel_close(&mut self) {
        self.confirm_close = false;
    }

    fn revert(&mut self) {
        self.text.clone_from(&self.saved);
        self.cancel_close();
    }

    fn select(&mut self, index: usize) {
        self.selected = None;
        self.text.clear();
        self.saved.clear();
        match read_tweak_file_bounded(&self.files[index].path) {
            Ok(text) => {
                self.selected = Some(index);
                self.saved.clone_from(&text);
                self.text = text;
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }
}

impl App {
    fn tweak_profile(&self, mo2: bool) -> Option<PathBuf> {
        resolve_owned_profile(
            self.home.as_ref()?,
            self.active_profile.as_deref(),
            &self.profile_choices,
            mo2,
        )
        .map(|(_, dir)| dir)
    }

    // Only the saved profile participates in Play, even during an unsaved drag.
    fn tweak_roots(&self, profile: Option<&Path>) -> Result<Vec<PathBuf>, String> {
        let Some(home) = &self.home else {
            return Ok(Vec::new());
        };
        if let Some(dir) = profile {
            ordered_mod_roots_from_modlist(&home.mods(), &read_profile_file(dir, "modlist.txt")?)
        } else {
            let enabled: HashSet<_> = self.mod_rows.iter()
                .filter(|row| row.on && !row.separator)
                .map(|row| row.name.to_ascii_lowercase())
                .collect();
            let mut dirs = mod_directories(&home.mods())?;
            dirs.retain(|(name, _)| enabled.contains(&name.to_ascii_lowercase()));
            Ok(dirs.into_iter().map(|(_, path)| path).collect())
        }
    }

    pub(in crate::app) fn reset_tweak_warnings(&mut self) {
        self.initweaks_hand_edited_warn = false;
        self.initweaks_confirm_overwrite = false;
        self.tweak_warning_key = None;
        self.refresh_ini_tweaks_warning();
    }

    pub(in crate::app) fn refresh_ini_tweaks_warning(&mut self) {
        if self.tweak_warning_key.as_ref().is_some_and(|(name, rev)| *name == self.active_profile && *rev == self.mod_mutation_gen) {
            return;
        }
        let profile = self.tweak_profile(mo2_read_only());
        self.tweaks_local_settings = profile.as_deref().is_some_and(profile_local_settings);
        self.tweak_warning_key = Some((self.active_profile.clone(), self.mod_mutation_gen));
        self.tweaks_need_local_settings = false;
        match self.tweak_roots(profile.as_deref()).and_then(|roots| needs_local_settings(&roots)) {
            Ok(needed) => self.tweaks_need_local_settings = !self.tweaks_local_settings && needed,
            Err(error) => self.message = Some((error, true)),
        }
    }

    pub(in crate::app) fn sync_open_profile_initweaks(
        &mut self,
        force: bool,
    ) -> Result<(), String> {
        self.sync_active_tweaks(force, mo2_read_only())
    }

    fn sync_active_tweaks(&mut self, force: bool, mo2: bool) -> Result<(), String> {
        self.initweaks_confirm_overwrite = false;
        let Some(dir) = self.tweak_profile(mo2) else {
            self.reset_tweak_warnings();
            return Ok(());
        };
        let home = self.home.clone().ok_or("Missing launcher home")?;
        if self.profile_dir_refused(&dir, &home) {
            return Err(format!("Refused to generate initweaks.ini in {}", dir.display()));
        }
        let roots = self.tweak_roots(Some(&dir))?;
        self.tweaks_local_settings = profile_local_settings(&dir);
        self.tweaks_need_local_settings = needs_local_settings(&roots)? && !self.tweaks_local_settings;
        let game = self.game().map(|g| g.root);
        let outcome = sync_profile_initweaks(&dir, &roots, game.as_deref(), mo2, force)?;
        self.initweaks_hand_edited_warn = outcome == InitweaksSyncOutcome::NeedsConfirmHandEdited;
        Ok(())
    }

    pub(in crate::app) fn update_profile_tweaks(&mut self) {
        self.tweak_warning_key = None;
        if let Err(error) = self.sync_open_profile_initweaks(false) {
            self.message = Some((error, true));
        }
    }

    fn checked_mod_root(&self, name: &str) -> Result<PathBuf, String> {
        let home = self.home.as_ref().ok_or("Missing launcher home")?;
        check_not_link_node(&home.root, true, true)?;
        let mods = home.mods();
        check_not_link_node(&mods, true, true)?;
        Self::one_name(name)?;
        let mut found = None;
        for entry in fs::read_dir(&mods).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let Ok(folder) = entry.file_name().into_string() else { continue };
            if skip_plugin_dir(&folder) || not_a_mod_folder(&folder) || !folder.eq_ignore_ascii_case(name) {
                continue;
            }
            if found.replace(entry.path()).is_some() {
                return Err(format!("Ambiguous mod folder: {name}"));
            }
        }
        let dir = found.ok_or_else(|| format!("Missing mod folder: {name}"))?;
        check_not_link_node(&dir, true, true)?;
        check_tweak_destination(&dir)?;
        let data = dir.join("Data");
        if let Err(dir_err) = check_not_link_node(&data, true, false) {
            if let Err(file_err) = check_not_link_node(&data, false, true) {
                let detail = if dir_err == file_err {
                    dir_err
                } else {
                    format!("{} is neither a directory nor a regular file", data.display())
                };
                return Err(format!("Invalid Data entry in mod folder {name}: {detail}"));
            }
        }
        Ok(dir)
    }

    pub(in crate::app) fn open_ini_tweaks_window(&mut self, name: String) {
        if self
            .ini_tweaks_win
            .as_ref()
            .is_some_and(IniTweaksWindowState::dirty)
        {
            self.message = Some((
                "Save or revert your INI tweak before opening another mod.".into(),
                true,
            ));
            return;
        }
        let result = self.checked_mod_root(&name).and_then(|dir| {
            Ok((discover_mod_ini_tweaks(&dir)?, read_enabled_tweaks(&dir)?))
        });
        let (files, enabled) = match result {
            Ok(result) => result,
            Err(error) => {
                self.message = Some((error, true));
                return;
            }
        };
        let mut win = IniTweaksWindowState {
            name,
            files,
            enabled,
            selected: None,
            saved: String::new(),
            text: String::new(),
            error: None,
            confirm_close: false,
        };
        if !win.files.is_empty() {
            win.select(0);
        }
        self.tweak_warning_key = None;
        self.refresh_ini_tweaks_warning();
        self.ini_tweaks_win = Some(win);
    }

    fn ini_tweak_row(&mut self, ui: &mut egui::Ui, win: &mut IniTweaksWindowState, index: usize, mo2: bool) {
        let file = &win.files[index];
        let dirty = win.dirty();
        let mut on = win.enabled.contains(&file.filename);
        let clicked = ui.horizontal(|ui| {
            if ui.add_enabled(!mo2, egui::Checkbox::without_text(&mut on)).changed() {
                let mut enabled = win.enabled.clone();
                if on {
                    enabled.push(file.filename.clone());
                } else {
                    enabled.retain(|name| name != &file.filename);
                }
                let game = self.game().map(|g| g.root);
                match self.checked_mod_root(&win.name).and_then(|dir| {
                    write_enabled_tweaks(&dir, &enabled, game.as_deref(), mo2)
                }) {
                    Ok(()) => {
                        win.enabled = enabled;
                        win.error = None;
                        self.update_profile_tweaks();
                    }
                    Err(e) => win.error = Some(e),
                }
            }
            ui.add_enabled(!dirty, theme::selectable(
                theme::Kind::Regular, win.selected == Some(index), &file.filename,
            )).on_hover_text(format!("{} bytes", file.size)).clicked()
        }).inner;
        if clicked {
            match self.checked_mod_root(&win.name) {
                Ok(_) => win.select(index),
                Err(e) => win.error = Some(e),
            }
        }
    }

    pub(in crate::app) fn ini_tweaks_window(&mut self, ctx: &egui::Context) {
        let Some(mut win) = self.ini_tweaks_win.take() else {
            return;
        };
        let mut open = true;
        let mo2 = mo2_read_only();
        egui::Window::new(format!("INI Tweaks — {}", win.name))
            .id(egui::Id::unique("ini_tweaks"))
            .open(&mut open)
            .default_size([680., 380.])
            .show(ctx, |ui| {
                if mo2 {
                    ui.label("Read-only under MO2");
                }
                ui.label(TWEAK_INFO);
                if self.tweaks_need_local_settings
                    || (!win.enabled.is_empty() && !self.tweaks_local_settings)
                {
                    ui.colored_label(theme::p().gold, LOCAL_WARNING);
                }
                if win.files.is_empty() {
                    ui.label("No .ini files in this mod’s INI Tweaks folder.");
                }
                ui.columns(2, |cols| {
                    egui::ScrollArea::vertical()
                        .id_salt("tweak_files")
                        .show(&mut cols[0], |ui| {
                            for index in 0..win.files.len() {
                                self.ini_tweak_row(ui, &mut win, index, mo2);
                            }
                        });
                    let Some(index) = win.selected else { return };
                    let ui = &mut cols[1];
                    ui.horizontal(|ui| {
                        let dirty = win.dirty();
                        if ui
                            .add_enabled(!mo2 && dirty, theme::button(theme::Kind::Regular, "Save"))
                            .clicked()
                        {
                            let game = self.game().map(|g| g.root);
                            let file = &mut win.files[index];
                            match self.checked_mod_root(&win.name).and_then(|dir| {
                                write_tweak_file_atomic(
                                    &dir,
                                    &file.filename,
                                    &win.text,
                                    game.as_deref(),
                                    mo2,
                                )
                            }) {
                                Ok(()) => {
                                    file.size = win.text.len() as u64;
                                    win.saved.clone_from(&win.text);
                                    win.cancel_close();
                                    win.error = None;
                                    self.update_profile_tweaks();
                                }
                                Err(e) => win.error = Some(e),
                            }
                        }
                        if ui
                            .add_enabled(dirty, theme::button(theme::Kind::Regular, "Revert"))
                            .clicked()
                        {
                            win.revert();
                        }
                        if dirty {
                            ui.label("Unsaved changes");
                        }
                    });
                    egui::ScrollArea::vertical()
                        .id_salt("tweak_editor")
                        .show(ui, |ui| {
                            ui.add(
                                theme::code_editor(&mut win.text)
                                    .interactive(!mo2)
                                    .char_limit(MAX_TWEAK_BYTES)
                                    .desired_rows(16),
                            );
                        });
                });
                if !win.dirty() {
                    win.cancel_close();
                }
                if win.confirm_close {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Discard unsaved changes?");
                        if ui.add(theme::button(theme::Kind::Regular, "Discard & close")).clicked() {
                            win.revert();
                            ui.close();
                        }
                        if ui.add(theme::button(theme::Kind::Regular, "Keep editing")).clicked() {
                            win.cancel_close();
                        }
                    });
                }
                if let Some(error) = &win.error {
                    ui.colored_label(theme::p().bad, error);
                }
            });
        if open || !win.request_close() {
            self.ini_tweaks_win = Some(win);
        }
    }

    pub(in crate::app) fn ini_tweaks_warning_strip(&mut self, ui: &mut egui::Ui) {
        if self.tweaks_need_local_settings {
            ui.colored_label(theme::p().gold, LOCAL_WARNING);
        }
        if self.tweaks_need_local_settings || self.initweaks_hand_edited_warn {
            ui.label(TWEAK_INFO);
        }
        if self.initweaks_hand_edited_warn {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    theme::p().gold,
                    "The active profile’s initweaks.ini has manual edits.",
                );
                if self.initweaks_confirm_overwrite {
                    ui.label("Replace those edits?");
                    if ui
                        .add(theme::button(theme::Kind::Regular, "Confirm"))
                        .clicked()
                    {
                        if let Err(error) = self.sync_open_profile_initweaks(true) {
                            self.message = Some((error, true));
                        }
                    }
                    if ui
                        .add(theme::button(theme::Kind::Regular, "Cancel"))
                        .clicked()
                    {
                        self.initweaks_confirm_overwrite = false;
                    }
                } else if ui
                    .add(theme::button(
                        theme::Kind::Regular,
                        "Regenerate initweaks.ini",
                    ))
                    .clicked()
                {
                    self.initweaks_confirm_overwrite = true;
                }
            });
        }
    }
}

const TWEAK_INFO: &str = "With LocalSettings=true the launcher builds <profile>/initweaks.ini for use with --mo2. Standalone --profile INI loading awaits engine support.";

const LOCAL_WARNING: &str =
    "Enable LocalSettings in the active profile to use its generated INI tweaks.";

fn needs_local_settings(roots: &[PathBuf]) -> Result<bool, String> {
    let mut needed = false;
    for dir in roots {
        let names = read_enabled_tweaks(dir)?;
        if !names.is_empty() && discover_mod_ini_tweaks(dir)?.iter().any(|file| names.contains(&file.filename)) {
            needed = true;
        }
    }
    Ok(needed)
}

#[cfg(test)]
mod tests {
    use super::InitweaksSyncOutcome::*;
    use super::*;

    #[test]
    fn merge_applies_priority_order_case_insensitive_last_wins() {
        let tweaks = [
            (
                "low.ini".into(),
                "[Display]\niSize W=1280\n; comment\nHeight=720\n[Other]\na=b".into(),
            ),
            (
                "high.ini".into(),
                "# ignored\n[display]\nisize w=1920".into(),
            ),
        ];
        assert_eq!(
            merge_ini_tweaks(&tweaks, false),
            format!("{GENERATED_HEADER}\n[Display]\niSize W=1920\nHeight=720\n[Other]\na=b\n")
        );
    }

    #[test]
    fn merge_emits_invalidate_older_files_by_default_when_local_settings_on() {
        assert_eq!(
            merge_ini_tweaks(&[], true),
            format!("{GENERATED_HEADER}\n[Archive]\nbInvalidateOlderFiles=1\n")
        );
    }

    #[test]
    fn merge_yields_to_explicit_mod_tweak_for_invalidate_older_files() {
        let tweaks = [(
            "archive.ini".into(),
            "[Archive]\nbInvalidateOlderFiles=0".into(),
        )];
        assert_eq!(
            merge_ini_tweaks(&tweaks, true),
            format!("{GENERATED_HEADER}\n[Archive]\nbInvalidateOlderFiles=0\n")
        );
    }

    #[test]
    fn profile_local_settings_matches_mo2_defaults() {
        let dir = test_dir();
        assert!(!profile_local_settings(&dir));
        fs::write(dir.join("Fallout.ini"), "").unwrap();
        for value in ["", "true", "1", "yes", "false", "0"] {
            let settings = if value.is_empty() {
                String::new()
            } else {
                format!("LocalSettings={value}")
            };
            fs::write(dir.join("settings.ini"), format!("[General]\n{settings}")).unwrap();
            assert_eq!(
                profile_local_settings(&dir),
                !matches!(value, "false" | "0"),
                "{value}"
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sync_never_clobbers_hand_edited_initweaks_silently() {
        let dir = test_dir();
        let path = dir.join("initweaks.ini");
        let original = b"\r\n; personal\r\n[Display]\r\nx=2\r\n";
        fs::write(&path, original).unwrap();
        fs::write(dir.join("settings.ini"), "[General]\nLocalSettings=true").unwrap();
        assert_eq!(
            sync_profile_initweaks(&dir, &[], None, false, false),
            Ok(KeptHandEdited)
        );
        assert_eq!(fs::read(&path).unwrap(), original);
        let mods = [dir.join("mod")];
        fs::create_dir_all(mods[0].join("INI Tweaks")).unwrap();
        fs::write(mods[0].join("INI Tweaks/a.ini"), "[Display]\nx=3").unwrap();
        write_enabled_tweaks(&mods[0], &["a.ini".into()], None, false).unwrap();
        assert_eq!(
            sync_profile_initweaks(&dir, &mods, None, false, false),
            Ok(NeedsConfirmHandEdited)
        );
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(
            sync_profile_initweaks(&dir, &mods, None, false, true),
            Ok(Written)
        );
        let merged = fs::read_to_string(path).unwrap();
        assert!(merged.starts_with(GENERATED_HEADER));
        assert!(merged.contains("[Display]\nx=3"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sync_writes_default_invalidate_older_files_when_local_settings_on_and_file_absent() {
        let dir = test_dir();
        fs::write(dir.join("settings.ini"), "[General]\nLocalSettings=true").unwrap();
        assert_eq!(
            sync_profile_initweaks(&dir, &[], None, false, false),
            Ok(Written)
        );
        assert_eq!(
            fs::read_to_string(dir.join("initweaks.ini")).unwrap(),
            format!("{GENERATED_HEADER}\n[Archive]\nbInvalidateOlderFiles=1\n")
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sync_respects_mod_and_filename_order_and_write_guards() {
        let dir = test_dir();
        let path = dir.join("initweaks.ini");
        assert_eq!(
            sync_profile_initweaks(&dir, &[], None, false, false),
            Ok(Skipped)
        );
        assert!(!path.exists());
        let mods = [dir.join("low"), dir.join("high")];
        for (index, folder) in mods.iter().enumerate() {
            fs::create_dir_all(folder.join("INI Tweaks")).unwrap();
            fs::write(
                folder.join("INI Tweaks/a.ini"),
                format!("[A]\nx={index}\ny=0"),
            )
            .unwrap();
            fs::write(folder.join("INI Tweaks/B.ini"), "[A]\ny=1").unwrap();
            fs::write(folder.join("INI Tweaks/z.ini"), "[A]\nx=9").unwrap();
            write_enabled_tweaks(folder, &["B.ini".into(), "a.ini".into()], None, false).unwrap();
        }
        fs::create_dir(dir.join("Data")).unwrap();
        fs::write(dir.join("Data/FalloutNV.esm"), "").unwrap();
        assert_eq!(
            sync_profile_initweaks(&dir, &mods, None, true, true),
            Ok(Skipped)
        );
        assert!(sync_profile_initweaks(&dir, &mods, Some(&dir), false, true).is_err());
        assert!(!path.exists());
        fs::write(&path, format!("\n{GENERATED_HEADER}\n")).unwrap();
        assert_eq!(
            sync_profile_initweaks(&dir, &mods, None, false, false),
            Ok(Written)
        );
        assert_eq!(
            fs::read_to_string(path).unwrap(),
            format!("{GENERATED_HEADER}\n[A]\nx=1\ny=1\n")
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sync_scans_only_the_prefix_of_large_initweaks() {
        let dir = test_dir();
        let path = dir.join("initweaks.ini");
        fs::write(dir.join("Fallout.ini"), "").unwrap();
        let body = ";".repeat(128 * 1024);
        let personal = format!("{body}\n");
        fs::write(&path, &personal).unwrap();
        assert_eq!(sync_profile_initweaks(&dir, &[], None, false, false), Ok(KeptHandEdited));
        assert_eq!(fs::read_to_string(&path).unwrap(), personal);

        let mut generated = format!("\u{feff}\r\n{GENERATED_HEADER}\r\n{body}").into_bytes();
        generated[4096] = 0xff; // Outside the ownership scan.
        fs::write(&path, generated).unwrap();
        assert_eq!(sync_profile_initweaks(&dir, &[], None, false, false), Ok(Written));
        assert_eq!(fs::read_to_string(path).unwrap(), merge_ini_tweaks(&[], true));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sync_protects_uncertain_headers_at_the_scan_limit() {
        let dir = test_dir();
        let path = dir.join("initweaks.ini");
        fs::write(dir.join("Fallout.ini"), "").unwrap();
        let mut invalid = vec![0xff, b'\n'];
        invalid.extend_from_slice(GENERATED_HEADER.as_bytes());
        for original in [
            invalid,
            format!("{}{GENERATED_HEADER}\n", "\n".repeat(4097)).into_bytes(),
            format!("{}{GENERATED_HEADER} extra", "\n".repeat(4096 - GENERATED_HEADER.len())).into_bytes(),
        ] {
            fs::write(&path, &original).unwrap();
            assert_eq!(sync_profile_initweaks(&dir, &[], None, false, false), Ok(KeptHandEdited));
            assert_eq!(fs::read(&path).unwrap(), original);
        }
        fs::write(&path, GENERATED_HEADER).unwrap();
        assert_eq!(sync_profile_initweaks(&dir, &[], None, false, false), Ok(Written));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sync_force_preserves_idle_generated_file_with_split_utf8_body() {
        let dir = test_dir();
        let path = dir.join("initweaks.ini");
        let original = generated_with_split_utf8_body();
        fs::write(&path, &original).unwrap();
        assert_eq!(sync_profile_initweaks(&dir, &[], None, false, true), Ok(Skipped));
        assert_eq!(fs::read(path).unwrap(), original);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sync_protects_lone_cr_but_accepts_crlf_and_eof_after_header() {
        let dir = test_dir();
        let path = dir.join("initweaks.ini");
        let mods = [dir.join("mod")];
        fs::create_dir_all(mods[0].join("INI Tweaks")).unwrap();
        fs::write(mods[0].join("INI Tweaks/a.ini"), "[Display]\nx=3").unwrap();
        write_enabled_tweaks(&mods[0], &["a.ini".into()], None, false).unwrap();
        for ending in ["\r\n", ""] {
            fs::write(&path, format!("{GENERATED_HEADER}{ending}")).unwrap();
            assert_eq!(sync_profile_initweaks(&dir, &mods, None, false, false), Ok(Written));
        }
        let original = format!("{GENERATED_HEADER}\r");
        fs::write(&path, &original).unwrap();
        assert_eq!(sync_profile_initweaks(&dir, &mods, None, false, false), Ok(NeedsConfirmHandEdited));
        assert_eq!(fs::read(path).unwrap(), original.as_bytes());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sync_updates_generated_file_with_split_utf8_body_without_confirmation() {
        let dir = test_dir();
        let path = dir.join("initweaks.ini");
        fs::write(&path, generated_with_split_utf8_body()).unwrap();
        let mods = [dir.join("mod")];
        fs::create_dir_all(mods[0].join("INI Tweaks")).unwrap();
        fs::write(mods[0].join("INI Tweaks/a.ini"), "[Display]\nx=3").unwrap();
        write_enabled_tweaks(&mods[0], &["a.ini".into()], None, false).unwrap();
        assert_eq!(sync_profile_initweaks(&dir, &mods, None, false, false), Ok(Written));
        assert_eq!(fs::read_to_string(path).unwrap(), format!("{GENERATED_HEADER}\n[Display]\nx=3\n"));
        fs::remove_dir_all(dir).unwrap();
    }

    fn generated_with_split_utf8_body() -> Vec<u8> {
        let mut bytes = format!("{GENERATED_HEADER}\n[Display]\nx=").into_bytes();
        bytes.resize(4095, b'a');
        bytes.extend_from_slice("é\n".as_bytes());
        assert_eq!(&bytes[4095..=4096], &[0xc3, 0xa9]);
        bytes
    }

    #[test]
    fn sync_force_skips_generated_file_without_local_settings_or_tweaks() {
        let dir = test_dir();
        let path = dir.join("initweaks.ini");
        let original = format!("{GENERATED_HEADER}\r\n[Display]\r\nx=2\r\n");
        fs::write(&path, &original).unwrap();
        assert_eq!(sync_profile_initweaks(&dir, &[], None, false, true), Ok(Skipped));
        assert_eq!(fs::read(&path).unwrap(), original.as_bytes());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sync_requires_an_exact_generated_header_or_explicit_force() {
        let dir = test_dir();
        let path = dir.join("initweaks.ini");
        for original in [String::new(), format!("{GENERATED_HEADER} \n"), format!("; mine\n{GENERATED_HEADER}")] {
            fs::write(&path, &original).unwrap();
            assert_eq!(sync_profile_initweaks(&dir, &[], None, false, false), Ok(KeptHandEdited));
            assert_eq!(fs::read_to_string(&path).unwrap(), original);
        }
        assert_eq!(sync_profile_initweaks(&dir, &[], None, false, true), Ok(Written));
        assert_eq!(fs::read_to_string(&path).unwrap(), format!("{GENERATED_HEADER}\n"));
        assert_eq!(sync_profile_initweaks(&dir, &[], None, false, false), Ok(Skipped));
        fs::remove_dir_all(dir).unwrap();
    }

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
    fn save_targets_loaded_profile_despite_different_row_selection() {
        let (mut app, home, dir) = tweaks_app();
        app.profile_pick = app.active_profile.clone();
        app.load_chosen_profile();
        let other = home.root.join("profiles/Other");
        let files = ["modlist.txt", "plugins.txt", "loadorder.txt", crate::app::PROFILE_LOCKS, "archives.txt", "note.txt"];
        for file in files {
            fs::write(other.join(file), file).unwrap();
        }
        app.profile_pick = Some("Other".into());
        app.mod_rows = read_modlist("+OldMod\n-ProfileMod\n-High");
        app.profile_note = "loaded".into();
        app.profile_archives = vec!["Loaded.bsa".into()];
        app.save_open_profile();
        assert_eq!(app.active_profile.as_deref(), Some("MyProfile"));
        assert!(fs::read_to_string(dir.join("modlist.txt")).unwrap().contains("+OldMod"));
        assert_eq!(fs::read(dir.join("note.txt")).unwrap(), b"loaded");
        assert_eq!(fs::read(dir.join("archives.txt")).unwrap(), b"Loaded.bsa\n");
        for file in files {
            assert_eq!(fs::read(other.join(file)).unwrap(), file.as_bytes());
        }
        fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn autosave_refuses_unsafe_profile_before_replacing_home_and_blocks_play() {
        let (mut app, home, dir) = tweaks_app();
        app.mods = App::profile_plugin_list("Example.esp", "Example.esp", None);
        let sentinel = home.root.join("sentinel");
        fs::write(&sentinel, "protected").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&sentinel, dir.join("modlist.txt.tmp")).unwrap();
        #[cfg(not(unix))]
        fs::create_dir(dir.join("modlist.txt.tmp")).unwrap();
        let order = home.root.join("mod-order.txt");
        fs::write(home.plugins_file(), "previous").unwrap();
        let old = fs::read(&order).unwrap();
        let saved = app.saved_lists.clone();
        app.remember_lists();
        assert!(app.mods_dirty && app.message.as_ref().unwrap().1);
        assert!(app.apply_mods().is_err());
        assert!(app.mods_dirty && !dir.join("initweaks.ini").exists());
        assert_eq!(app.saved_lists, saved);
        assert!(app.ready_to_start(false).is_none());
        assert!(app.message.unwrap().0.contains("not started"));
        assert_eq!(fs::read(&sentinel).unwrap(), b"protected");
        assert_eq!(fs::read(home.plugins_file()).unwrap(), b"previous");
        assert_eq!(fs::read(order).unwrap(), old);
        fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn apply_synthesizes_from_newly_saved_profile_rows() {
        let (mut app, home, dir) = tweaks_app();
        app.profile_pick = app.active_profile.clone();
        app.load_chosen_profile();
        app.mods = App::profile_plugin_list("Example.esp", "Example.esp", None);
        app.mod_rows.iter_mut().find(|r| r.name == "OldMod").unwrap().on = true;
        app.apply_mods().unwrap();
        assert!(fs::read_to_string(dir.join("modlist.txt")).unwrap().contains("+OldMod"));
        assert!(fs::read_to_string(dir.join("initweaks.ini")).unwrap().contains("OldMod=1"));
        fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn unlisted_mod_wins_in_both_launch_layers_and_tweaks() {
        let (mut app, home, dir) = tweaks_app();
        let text = "-OldMod\n+ProfileMod\n";
        fs::write(dir.join("modlist.txt"), text).unwrap();
        assert_eq!(mod_layers_from_modlist(&home.mods(), text).unwrap().last().unwrap(), &home.mods().join("High/Data"));
        app.sync_open_profile_initweaks(false).unwrap();
        assert!(fs::read_to_string(dir.join("initweaks.ini")).unwrap().contains("winner=High"));
        fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn unreadable_metadata_preserves_generated_tweaks() {
        let (mut app, home, dir) = tweaks_app();
        app.sync_open_profile_initweaks(false).unwrap();
        let path = dir.join("initweaks.ini");
        let old = fs::read(&path).unwrap();
        let root = home.mods().join("High");
        let meta = root.join("meta.ini");
        fs::remove_file(&meta).unwrap();
        assert!(read_enabled_tweaks(&root).unwrap().is_empty());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&path, &meta).unwrap();
            assert!(read_enabled_tweaks(&root).is_err());
            assert!(app.sync_open_profile_initweaks(false).is_err());
            assert_eq!(fs::read(&path).unwrap(), old);
            fs::remove_file(&meta).unwrap();
        }
        for bytes in [vec![255], vec![0; MAX_TWEAK_BYTES + 1]] {
            fs::write(&meta, bytes).unwrap();
            assert!(read_enabled_tweaks(&root).is_err());
            assert!(app.sync_open_profile_initweaks(false).is_err());
            assert_eq!(fs::read(&path).unwrap(), old);
            app.open_ini_tweaks_window("High".into());
            assert!(app.ini_tweaks_win.is_none());
            app.message = None;
            app.reset_tweak_warnings();
            assert!(app.message.as_ref().unwrap().1);
        }
        fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn lowercase_profile_ini_and_mod_folder_match_editor_and_sync() {
        let (mut app, home, dir) = tweaks_app();
        fs::write(dir.join("fallout.ini"), "").unwrap();
        fs::rename(home.mods().join("High"), home.mods().join("example")).unwrap();
        fs::write(dir.join("modlist.txt"), "+Example\n-OldMod\n-ProfileMod").unwrap();
        app.open_ini_tweaks_window("Example".into());
        assert!(app.ini_tweaks_win.is_some());
        app.sync_open_profile_initweaks(false).unwrap();
        let text = fs::read_to_string(dir.join("initweaks.ini")).unwrap();
        assert!(text.contains("High=1") && text.contains("bInvalidateOlderFiles=1"));
        if fs::create_dir(home.mods().join("Example")).is_ok() {
            app.ini_tweaks_win = None;
            app.open_ini_tweaks_window("Example".into());
            assert!(app.ini_tweaks_win.is_none());
            assert!(app.sync_open_profile_initweaks(false).is_err());
        }
        fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn checked_mod_root_ignores_unrelated_case_collision_and_rejects_bad_data_entry() {
        #[cfg(unix)]
        let base = PathBuf::from("/tmp");
        #[cfg(not(unix))]
        let base = std::env::temp_dir();
        let root = base.join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&root).unwrap();
        let home = EngineHome::new(root);
        let example = home.mods().join("example");
        fs::create_dir_all(example.join("Data")).unwrap();
        fs::create_dir_all(home.mods().join("OtherA")).unwrap();
        let _ = fs::create_dir(home.mods().join("othera"));
        let mut app = App::initial_state(Some(home.clone()));
        app.open_ini_tweaks_window("Example".into());
        assert!(app.ini_tweaks_win.is_some());
        #[cfg(unix)]
        {
            fs::remove_dir(example.join("Data")).unwrap();
            std::os::unix::fs::symlink(home.mods().join("OtherA"), example.join("Data")).unwrap();
            let err = app.checked_mod_root("Example").unwrap_err();
            assert!(err.contains("Invalid Data entry") && !err.contains("Missing mod folder"), "{err}");
            fs::remove_file(example.join("Data")).unwrap();
            let _listener = std::os::unix::net::UnixListener::bind(example.join("Data")).unwrap();
            let err = app.checked_mod_root("Example").unwrap_err();
            assert!(err.contains("Invalid Data entry") && !err.contains("Missing mod folder"), "{err}");
        }
        fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn failed_autosave_caches_warning_until_mod_change() {
        let (mut app, home, _) = tweaks_app();
        app.active_profile = None;
        app.mods = App::profile_plugin_list("Example.esp", "Example.esp", None);
        app.plugins_file_read_error = true;
        app.remember_lists();
        assert!(!app.tweaks_need_local_settings);
        app.plugins_file_read_error = false;
        fs::create_dir(home.plugins_file()).unwrap();
        app.remember_lists();
        assert!(app.tweaks_need_local_settings);
        write_enabled_tweaks(&home.mods().join("OldMod"), &[], None, false).unwrap();
        app.remember_lists();
        app.refresh_ini_tweaks_warning();
        assert!(app.tweaks_need_local_settings);
        app.bump_mod_mutation();
        app.remember_lists();
        assert!(!app.tweaks_need_local_settings);
        fs::remove_dir_all(home.root).unwrap();
    }

    fn tweaks_app() -> (App, EngineHome, PathBuf) {
        let home = launch_home();
        let dir = home.root.join("profiles/MyProfile");
        for name in ["OldMod", "ProfileMod", "High"] {
            let root = home.mods().join(name);
            fs::create_dir_all(root.join("Data")).unwrap();
            fs::create_dir_all(root.join("INI Tweaks")).unwrap();
            fs::write(
                root.join("INI Tweaks/a.ini"),
                format!("[Test]\n{name}=1\nwinner={name}"),
            )
            .unwrap();
            write_enabled_tweaks(&root, &["a.ini".into()], None, false).unwrap();
        }
        fs::write(dir.join("modlist.txt"), "-OldMod\n+High\n+ProfileMod\n").unwrap();
        let other = home.root.join("profiles/Other");
        fs::create_dir(&other).unwrap();
        fs::write(other.join("modlist.txt"), "+OldMod").unwrap();
        let mut app = App::initial_state(Some(home.clone()));
        app.profile_choices = App::profile_folders(&home.root.join("profiles"));
        app.active_profile = Some("MyProfile".into());
        app.profile_pick = Some("Other".into());
        app.mod_rows = read_modlist("+OldMod\n-ProfileMod\n-High");
        app.mods_dirty = true;
        (app, home, dir)
    }

    #[test]
    fn review_protected_documents_block_profile_and_mod_writes() {
        let temp = test_dir();
        let home = EngineHome::new(temp.join("My Games/FalloutNV/Launcher"));
        let profile = home.root.join("profiles/Profile");
        let root = home.mods().join("Patch");
        let file = root.join("INI Tweaks/a.ini");
        fs::create_dir_all(&profile).unwrap();
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(profile.join("modlist.txt"), "+Patch").unwrap();
        fs::write(profile.join("settings.ini"), "[General]\nLocalSettings=true").unwrap();
        fs::write(&file, "original").unwrap();
        let mut app = App::initial_state(Some(home.clone()));
        app.profile_choices = App::profile_folders(&home.root.join("profiles"));
        app.active_profile = Some("Profile".into());

        let app_sync = app.sync_open_profile_initweaks(false);
        let direct = sync_profile_initweaks(&profile, &[], None, false, true);
        let edit = write_tweak_file_atomic(&root, "a.ini", "changed", None, false);
        let toggle = write_enabled_tweaks(&root, &["a.ini".into()], None, false);
        app.open_ini_tweaks_window("Patch".into());
        assert!(app_sync.unwrap_err().contains("initweaks.ini"));
        assert!(direct.is_err());
        assert!(edit.is_err());
        assert!(toggle.is_err());
        assert!(app.ini_tweaks_win.is_none());
        assert!(!profile.join("initweaks.ini").exists());
        assert!(!root.join("meta.ini").exists());
        assert_eq!(fs::read_to_string(file).unwrap(), "original");
        fs::remove_dir_all(temp).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn review_existing_ancestor_cannot_hide_original_documents() {
        let temp = test_dir();
        let protected = temp.join("My Games/FalloutNV");
        fs::create_dir_all(protected.join("mod")).unwrap();
        fs::create_dir(protected.join("profile")).unwrap();
        let alias = temp.join("alias");
        std::os::unix::fs::symlink(&protected, &alias).unwrap();
        assert!(write_enabled_tweaks(&alias.join("mod"), &["a.ini".into()], None, false).is_err());
        assert!(sync_profile_initweaks(&alias.join("profile"), &[], None, false, true).is_err());
        assert!(!protected.join("profile/initweaks.ini").exists());
        assert!(!protected.join("mod/meta.ini").exists());
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn review_dirty_editor_requires_an_explicit_close_decision() {
        let (mut app, home, _) = tweaks_app();
        app.open_ini_tweaks_window("OldMod".into());
        let mut win = app.ini_tweaks_win.take().unwrap();
        assert!(win.request_close());
        let original = win.saved.clone();
        win.text.push_str("\nunsaved=1");
        let buffer = win.text.clone();
        assert!(!win.request_close());
        assert!(win.confirm_close);
        assert_eq!(win.text, buffer);
        win.cancel_close();
        assert!(!win.confirm_close && win.dirty());
        assert_eq!(win.text, buffer);
        assert!(!win.request_close());
        win.revert();
        assert!(!win.confirm_close && !win.dirty());
        assert!(win.request_close());
        win.text.push_str("\nunsaved=2");
        assert!(!win.request_close());
        win.revert();
        assert!(win.request_close());
        assert!(!win.confirm_close && !win.dirty());
        assert_eq!(win.text, original);
        assert_eq!(fs::read_to_string(&win.files[0].path).unwrap(), original);
        fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn review_no_profile_warning_follows_mod_toggles_and_autosave() {
        let (mut app, home, _) = tweaks_app();
        app.active_profile = None;
        app.mod_rows = read_modlist("-OldMod");
        app.reset_tweak_warnings();
        assert!(!app.tweaks_need_local_settings);
        app.set_mod_on(0, true);
        assert!(app.tweaks_need_local_settings);
        app.set_mod_on(0, false);
        assert!(!app.tweaks_need_local_settings);
        app.mod_selected.right_click("OldMod");
        for on in [true, false] {
            app.set_selected_mods(on);
            assert_eq!(app.tweaks_need_local_settings, on);
        }
        app.mods = App::profile_plugin_list("Example.esp", "Example.esp", None);
        for on in [true, false] {
            app.mod_rows[0].on = on;
            app.mods_dirty = true;
            app.remember_lists();
            assert_eq!(app.tweaks_need_local_settings, on);
        }
        fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn play_sync_uses_saved_active_mod_roots_and_priority() {
        let (mut app, home, dir) = tweaks_app();
        app.sync_open_profile_initweaks(false).unwrap();
        let text = fs::read_to_string(dir.join("initweaks.ini")).unwrap();
        assert!(
            text.contains("ProfileMod=1") && text.contains("winner=High"),
            "{text}"
        );
        assert!(!text.contains("OldMod"));
        assert!(!home.root.join("profiles/Other/initweaks.ini").exists());
        assert_eq!(
            fs::read_to_string(dir.join("modlist.txt")).unwrap(),
            "-OldMod\n+High\n+ProfileMod\n"
        );
        assert!(!dir.join("plugins.txt").exists());
        assert!(app.mods_dirty);
        fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn hand_edits_require_confirmation_scoped_to_loaded_profile() {
        let (mut app, home, dir) = tweaks_app();
        let path = dir.join("initweaks.ini");
        fs::write(&path, "manual").unwrap();
        app.sync_open_profile_initweaks(false).unwrap();
        assert!(app.initweaks_hand_edited_warn);
        assert_eq!(fs::read_to_string(&path).unwrap(), "manual");
        app.initweaks_confirm_overwrite = true;
        app.sync_open_profile_initweaks(true).unwrap();
        assert!(fs::read_to_string(&path)
            .unwrap()
            .starts_with(GENERATED_HEADER));
        assert!(!app.initweaks_hand_edited_warn && !app.initweaks_confirm_overwrite);
        fs::write(&path, "manual").unwrap();
        app.sync_open_profile_initweaks(false).unwrap();
        app.initweaks_confirm_overwrite = true;
        app.load_chosen_profile();
        assert_eq!(app.active_profile.as_deref(), Some("Other"));
        assert!(!app.initweaks_hand_edited_warn && !app.initweaks_confirm_overwrite);
        fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn local_settings_warning_uses_saved_enabled_tweaks() {
        let (mut app, home, dir) = tweaks_app();
        for (value, expected) in [("false", true), ("true", false)] {
            fs::write(
                dir.join("settings.ini"),
                format!("[General]\nLocalSettings={value}"),
            )
            .unwrap();
            app.reset_tweak_warnings();
            assert_eq!(app.tweaks_need_local_settings, expected);
        }
        fs::write(dir.join("settings.ini"), "[General]\nLocalSettings=false").unwrap();
        for name in ["High", "ProfileMod"] {
            write_enabled_tweaks(&home.mods().join(name), &[], None, false).unwrap();
        }
        app.reset_tweak_warnings();
        assert!(!app.tweaks_need_local_settings);
        fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn mo2_and_no_active_profile_skip_even_forced_sync() {
        let (mut app, home, dir) = tweaks_app();
        app.sync_active_tweaks(true, true).unwrap();
        assert!(!dir.join("initweaks.ini").exists());
        app.active_profile = None;
        app.sync_open_profile_initweaks(false).unwrap();
        assert!(app.tweaks_need_local_settings);
        assert!(!dir.join("initweaks.ini").exists());
        assert!(!home.root.join("profiles/Other/initweaks.ini").exists());
        fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn profile_launch_plan_uses_profile_modlist_even_when_home_mod_order_differs() {
        let home = launch_home();
        let dir = home.root.join("profiles/MyProfile");
        let choices = [("MyProfile".into(), dir.clone())];
        let (owned, layers, extra) = profile_launch_plan(&home, Some("MyProfile"), &choices, false).unwrap();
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
                profile_launch_plan(&home, pick, &choices, mo2).unwrap(),
                (None, vec![home.mods().join("OldMod")], vec![])
            );
        }
        fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn profile_launch_plan_errors_on_case_collision_or_symlinked_mods() {
        let home = launch_home();
        let choices = [("MyProfile".into(), home.root.join("profiles/MyProfile"))];
        fs::create_dir(home.mods().join("Dup")).unwrap();
        if fs::create_dir(home.mods().join("dup")).is_ok() {
            let err = profile_launch_plan(&home, Some("MyProfile"), &choices, false).unwrap_err();
            assert!(err.contains("Ambiguous"), "{err}");
            fs::remove_dir(home.mods().join("dup")).unwrap();
        }
        #[cfg(unix)]
        {
            let real = home.root.join("mods_real");
            fs::rename(home.mods(), &real).unwrap();
            std::os::unix::fs::symlink(&real, home.mods()).unwrap();
            let err = profile_launch_plan(&home, Some("MyProfile"), &choices, false).unwrap_err();
            assert!(err.contains("symbolic link"), "{err}");
        }
        fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn profile_extra_args_counted_by_windows_command_line_check() {
        use crate::launch::{WINDOWS_COMMAND_LINE_MAX, check_command_line, command_line_units};
        let home = launch_home();
        let choices = [("MyProfile".into(), home.root.join("profiles/MyProfile"))];
        let (_, layers, extra) = profile_launch_plan(&home, Some("MyProfile"), &choices, false).unwrap();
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
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        // Keep the Unix socket within sun_path even with a long TMPDIR.
        #[cfg(unix)]
        let base = PathBuf::from("/tmp");
        #[cfg(not(unix))]
        let base = std::env::temp_dir();
        let tmp = Fixture(base.join(uuid::Uuid::new_v4().to_string()));
        fs::create_dir(&tmp.0).unwrap();
        let mods = tmp.0.join("mods");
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
            let _listener = std::os::unix::net::UnixListener::bind(mods.join("SocketMod/Data")).unwrap();
        }
        // MO2 modlist.txt is highest priority first.
        let modlist = "# This file was automatically generated by Mod Organizer.\r\n+HighMod\r\n-OffMod\r\n-Core_separator\r\n+LowMod\r\n";
        let layers = mod_layers_from_modlist(&mods, modlist).unwrap();
        assert_eq!(
            layers,
            vec![
                mods.join("LowMod"),
                mods.join("HighMod/Data"),
                mods.join("UnlistedMod")
            ]
        );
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
    #[test]
    fn discover_finds_case_insensitive_dir_and_ext_and_sorts_ascii_lowercase() {
        let root = test_dir();
        let dir = root.join("ini tweaks");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("B.INI"), "bb").unwrap();
        fs::write(dir.join("a.ini"), "a").unwrap();
        fs::write(dir.join("ignore.txt"), "").unwrap();
        fs::create_dir(dir.join("folder.ini")).unwrap();
        let tweaks = discover_mod_ini_tweaks(&root).unwrap();
        assert_eq!(
            tweaks.iter().map(|t| t.filename.as_str()).collect::<Vec<_>>(),
            ["a.ini", "B.INI"]
        );
        assert_eq!(tweaks[0].path, dir.join("a.ini"));
        assert_eq!(tweaks[1].size, 2);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn discover_skips_symlinks_and_caps_at_max_tweaks() {
        let root = test_dir();
        let dir = root.join("INI Tweaks");
        fs::create_dir(&dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            fs::write(root.join("meta.ini"), "").unwrap();
            symlink(root.join("meta.ini"), dir.join("link.ini")).unwrap();
            assert!(discover_mod_ini_tweaks(&root).unwrap().is_empty());
            let other = root.join("other");
            fs::create_dir(&other).unwrap();
            symlink(&dir, other.join("INI Tweaks")).unwrap();
            assert!(discover_mod_ini_tweaks(&other).is_err());
        }
        for i in 0..MAX_TWEAKS_PER_MOD {
            fs::write(dir.join(format!("{i}.ini")), "").unwrap();
        }
        assert_eq!(discover_mod_ini_tweaks(&root).unwrap().len(), MAX_TWEAKS_PER_MOD);
        fs::write(dir.join("extra.ini"), "").unwrap();
        assert!(discover_mod_ini_tweaks(&root).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_tweak_file_rejects_oversize_and_non_utf8() {
        let root = test_dir();
        let file = root.join("a.ini");
        fs::write(&file, vec![0; MAX_TWEAK_BYTES + 1]).unwrap();
        assert!(read_tweak_file_bounded(&file).is_err());
        fs::write(&file, [0xff]).unwrap();
        assert!(read_tweak_file_bounded(&file).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn comma_tweak_is_discovered_edited_and_enabled_independently() {
        let root = test_dir();
        let dir = root.join("INI Tweaks");
        fs::create_dir(&dir).unwrap();
        for name in ["a,b.ini", "b.ini"] {
            fs::write(dir.join(name), "old").unwrap();
        }
        let tweaks = discover_mod_ini_tweaks(&root).unwrap();
        assert_eq!(tweaks.iter().map(|t| t.filename.as_str()).collect::<Vec<_>>(), ["a,b.ini", "b.ini"]);
        write_tweak_file_atomic(&root, "a,b.ini", "new", None, false).unwrap();
        assert_eq!(read_tweak_file_bounded(&dir.join("a,b.ini")).unwrap(), "new");
        assert_eq!(read_tweak_file_bounded(&dir.join("b.ini")).unwrap(), "old");

        let names = ["a,b.ini".into(), "b.ini".into()];
        for selection in [&names[..1], &names[..], &names[..0]] {
            write_enabled_tweaks(&root, selection, None, false).unwrap();
            assert_eq!(read_enabled_tweaks(&root).unwrap(), selection);
            let meta = fs::read_to_string(root.join("meta.ini")).unwrap();
            let stored = fnv_install::ini_get(&meta, "General", "iniTweaks").unwrap();
            assert_eq!(stored, serde_json::to_string(selection).unwrap());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn legacy_comma_value_is_one_filename() {
        let root = test_dir();
        fs::write(root.join("meta.ini"), "[General]\niniTweaks= a,b.ini \n").unwrap();
        assert_eq!(read_enabled_tweaks(&root).unwrap(), ["a,b.ini"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bracketed_tweak_loads_from_bare_value_and_round_trips_in_json() {
        let root = test_dir();
        fs::write(root.join("meta.ini"), "[General]\niniTweaks=[Patch].ini\n").unwrap();
        assert_eq!(read_enabled_tweaks(&root).unwrap(), ["[Patch].ini"]);

        let enabled = ["[Patch].ini".into(), "b.ini".into()];
        write_enabled_tweaks(&root, &enabled, None, false).unwrap();
        assert_eq!(read_enabled_tweaks(&root).unwrap(), enabled);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn enabled_json_deduplicates_and_rejects_invalid_entries() {
        let root = test_dir();
        let meta = root.join("meta.ini");
        fs::write(&meta, "[General]\niniTweaks=[\"a.ini\",\"../evil.ini\",\"a.ini\",\"b.ini\"]").unwrap();
        assert_eq!(read_enabled_tweaks(&root).unwrap(), ["a.ini", "b.ini"]);
        fs::write(&meta, "[General]\niniTweaks=[\"unclosed").unwrap();
        assert!(read_enabled_tweaks(&root).unwrap().is_empty());
        write_enabled_tweaks(&root, &["b.ini".into(), "b.ini".into()], None, false).unwrap();
        assert!(fs::read_to_string(meta).unwrap().contains("iniTweaks=[\"b.ini\"]"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn enabled_tweaks_round_trip_preserves_other_meta_ini_sections() {
        let root = test_dir();
        let meta = root.join("meta.ini");
        let before = "; comment\r\n[General]\r\nversion=1\r\nnotes=ok\r\ncategory=3\r\n";
        let after = "# keep\r\n[Other]\r\niniTweaks=other.ini\r\n";
        fs::write(&meta, format!("{before}iniTweaks=old.ini\r\n{after}")).unwrap();
        assert_eq!(read_enabled_tweaks(&root).unwrap(), ["old.ini"]);
        let enabled = ["a.ini".into(), "B.INI".into()];
        write_enabled_tweaks(&root, &enabled, None, false).unwrap();
        assert_eq!(read_enabled_tweaks(&root).unwrap(), enabled);
        let body = fs::read_to_string(&meta).unwrap();
        assert!(body.starts_with(before) && body.ends_with(after));
        assert!(write_enabled_tweaks(&root, &[], None, true).is_err());
        assert!(write_enabled_tweaks(&root, &["../bad.ini".into()], None, false).is_err());
        assert!(write_enabled_tweaks(&root, &[], Some(&root), false).is_err());
        assert_eq!(fs::read_to_string(&meta).unwrap(), body);
        fs::remove_file(&meta).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("outside"), &meta).unwrap();
            assert!(write_enabled_tweaks(&root, &enabled, None, false).is_err());
            fs::remove_file(&meta).unwrap();
        }
        write_enabled_tweaks(&root, &enabled, None, false).unwrap();
        assert_eq!(read_enabled_tweaks(&root).unwrap(), enabled);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn write_tweak_file_atomic_refuses_traversal_symlinks_and_mo2() {
        let root = test_dir();
        let dir = root.join("ini tweaks");
        fs::create_dir(&dir).unwrap();
        let path = dir.join("a.ini");
        fs::write(&path, "old").unwrap();
        for name in ["../evil.ini", "..\\evil.ini", "a.txt"] {
            assert!(write_tweak_file_atomic(&root, name, "", None, false).is_err());
        }
        assert!(write_tweak_file_atomic(&root, "a.ini", "", None, true).is_err());
        assert!(write_tweak_file_atomic(&root, "a.ini", "", Some(&root), false).is_err());
        assert!(write_tweak_file_atomic(&root, "a.ini", &"x".repeat(MAX_TWEAK_BYTES + 1), None, false).is_err());
        assert_eq!(read_tweak_file_bounded(&path).unwrap(), "old");
        let alias = root.join("alias");
        fs::hard_link(&path, &alias).unwrap();
        write_tweak_file_atomic(&root, "a.ini", "new", None, false).unwrap();
        assert_eq!(fs::read(alias).unwrap(), b"old");
        assert_eq!(read_tweak_file_bounded(&path).unwrap(), "new");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&path, dir.join("link.ini")).unwrap();
            assert!(read_tweak_file_bounded(&dir.join("link.ini")).is_err());
            assert!(write_tweak_file_atomic(&root, "link.ini", "", None, false).is_err());
        }
        fs::remove_dir_all(root).unwrap();
    }
}
