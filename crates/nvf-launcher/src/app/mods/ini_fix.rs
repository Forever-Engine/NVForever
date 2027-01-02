//! Profile INIs and restoring disabled providers for the selected save.
use super::super::*;
use std::fs;
use std::io::{self, Read, Write};

const FILES: [&str; 3] = ["Fallout.ini", "FalloutPrefs.ini", "FalloutCustom.ini"];
const LIMIT: usize = 512 * 1024;

fn mo2_read_only() -> bool {
    mods_warning::mo2_start(fnv_install::mo2::usvfs_loaded(), std::env::args_os().skip(1))
}

fn check_node(path: &Path, directory: bool) -> io::Result<()> {
    let metadata = match path.symlink_metadata() {
        Err(e) if !directory && e.kind() == io::ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("Refusing a reparse point"));
        }
    }
    let expected_type = if directory {
        metadata.is_dir()
    } else {
        metadata.is_file()
    };
    if metadata.is_symlink() || !expected_type {
        return Err(io::Error::other(format!("Unsafe INI path {}", path.display())));
    }
    Ok(())
}

#[derive(Clone, PartialEq)]
struct Location {
    root: PathBuf,
    dir: PathBuf,
}

impl Location {
    fn target(&self, file: &str, game: Option<&GameInstall>) -> io::Result<PathBuf> {
        check_node(&self.root, true)?;
        let root = self.root.canonicalize()?;
        if self.dir != self.root {
            let profiles = self.root.join("profiles");
            if self.dir.parent() != Some(profiles.as_path()) {
                return Err(io::Error::other("Profile is outside launcher profiles"));
            }
            check_node(&profiles, true)?;
            check_node(&self.dir, true)?;
        }
        let dir = self.dir.canonicalize()?;
        if !dir.starts_with(root) || App::under_original_documents(&dir) || !FILES.contains(&file) {
            return Err(io::Error::other("Unsafe INI location"));
        }
        let path = dir.join(file);
        check_node(&path, false)?;
        guard_write(&path, game).map_err(io::Error::other)?;
        Ok(path)
    }

    fn read(&self, file: &str, game: Option<&GameInstall>) -> io::Result<String> {
        let path = self.target(file, game)?;
        let input = match fs::File::open(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(String::new()),
            result => result?,
        };
        let mut bytes = Vec::new();
        input.take(LIMIT as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > LIMIT {
            return Err(io::Error::other("INI exceeds 512 KiB"));
        }
        String::from_utf8(bytes).map_err(io::Error::other)
    }

    fn save(&self, file: &str, text: &str, game: Option<&GameInstall>, read_only: bool) -> io::Result<()> {
        if read_only {
            return Err(io::Error::other("Read-only profile"));
        }
        if text.len() > LIMIT {
            return Err(io::Error::other("INI exceeds 512 KiB"));
        }
        // Recheck the existing file even if the editor was opened before it changed.
        self.read(file, game)?;
        let path = self.target(file, game)?;
        let temp = path.with_file_name(format!(".{file}.{}.tmp", std::process::id()));
        guard_write(&temp, game).map_err(io::Error::other)?;
        let mut output = fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
        let result = output.write_all(text.as_bytes()).and_then(|()| output.sync_all());
        drop(output);
        result.and_then(|()| fs::rename(&temp, path)).inspect_err(|_| {
            let _ = fs::remove_file(temp);
        })
    }
}

struct Document {
    text: String,
    dirty: bool,
}

pub(in crate::app) struct IniEditor {
    location: Result<Location, String>,
    tab: usize,
    docs: [Option<Result<Document, String>>; 3],
    status: String,
}

impl App {
    fn ini_location(&self) -> Result<Location, String> {
        let home = self.home.as_ref().ok_or("No launcher home")?;
        let dir = if let Some(name) = &self.profile_pick {
            let dir = self.picked_profile_dir().ok_or("Profile unavailable")?;
            if !self.profile_owned(&dir) || home.launcher_profile_dir(name).as_ref().ok() != Some(&dir) {
                return Err("This profile is read-only.".into());
            }
            dir
        } else {
            home.root.clone()
        };
        Ok(Location {
            root: home.root.clone(),
            dir,
        })
    }

    pub(in crate::app) fn open_ini_editor(&mut self) {
        if self.ini_editor.is_some() {
            return;
        }
        self.ini_editor = Some(IniEditor {
            location: self.ini_location(),
            tab: 0,
            docs: Default::default(),
            status: String::new(),
        });
    }

    pub(in crate::app) fn ini_editor_window(&mut self, ctx: &egui::Context) {
        let Some(mut editor) = self.ini_editor.take() else {
            return;
        };
        let mut open = true;
        egui::Window::new("Profile INI Editor")
            .id(egui::Id::unique("profile-ini-editor"))
            .open(&mut open)
            .default_width(580.0)
            .show(ctx, |ui| {
                let location = match &editor.location {
                    Ok(location) => location,
                    Err(error) => {
                        ui.label(error);
                        return;
                    }
                };
                ui.label(location.dir.display().to_string());
                ui.horizontal_wrapped(|ui| {
                    for (i, file) in FILES.iter().enumerate() {
                        if theme::selectable_value(ui, &mut editor.tab, i, *file).clicked() {
                            editor.status.clear();
                        }
                    }
                });
                let file = FILES[editor.tab];
                let game = self.game();
                let doc = editor.docs[editor.tab].get_or_insert_with(|| {
                    location
                        .read(file, game.as_ref())
                        .map(|text| Document { text, dirty: false })
                        .map_err(|e| e.to_string())
                });
                let doc = match doc {
                    Ok(doc) => doc,
                    Err(error) => {
                        ui.label(error.as_str());
                        return;
                    }
                };
                let read_only = mo2_read_only() || self.ini_location().as_ref() != Ok(location);
                if read_only {
                    ui.label("Read-only. Reopen the editor in a writable profile to make changes.");
                }
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if ui
                        .add_enabled(
                            !read_only,
                            theme::ini_text(&mut doc.text).id(egui::Id::unique(("ini-text", &location.dir, file))),
                        )
                        .changed()
                    {
                        doc.dirty = true;
                        editor.status.clear();
                    }
                });
                if ui
                    .add_enabled(!read_only && doc.dirty, theme::button(theme::Kind::Regular, "Save"))
                    .clicked()
                {
                    editor.status = match location.save(file, &doc.text, game.as_ref(), read_only) {
                        Ok(()) => {
                            doc.dirty = false;
                            format!("Saved {file}")
                        }
                        Err(e) => e.to_string(),
                    };
                }
                ui.label(&editor.status);
            });
        if open {
            self.ini_editor = Some(editor);
        }
    }
}

fn find_disabled_mods_for_save_plugins(
    missing_or_disabled_plugins: &[String],
    mod_rows: &[ModRow],
    row_plugins: &HashMap<String, Vec<String>>,
) -> Vec<(String, Vec<String>)> {
    let mut matches = Vec::new();
    for row in mod_rows.iter().filter(|row| !row.on && !row.separator) {
        let Some(provided) = row_plugins.get(&row.name) else {
            continue;
        };
        let mut found = Vec::new();
        for plugin in missing_or_disabled_plugins {
            if provided.iter().any(|p| p.eq_ignore_ascii_case(plugin))
                && !found.iter().any(|p: &String| p.eq_ignore_ascii_case(plugin))
            {
                found.push(plugin.clone());
            }
        }
        if !found.is_empty() {
            matches.push((row.name.clone(), found));
        }
    }
    matches
}

impl App {
    pub(in crate::app) fn fix_mods_button(&mut self, ui: &mut egui::Ui) {
        let Some(save) = &self.newest else { return };
        let Some(list) = &self.mods else { return };
        let active: HashSet<_> = list
            .entries
            .iter()
            .filter(|e| e.active)
            .map(|e| e.name.to_ascii_lowercase())
            .collect();
        let missing: Vec<_> = save
            .plugins
            .iter()
            .filter(|p| !active.contains(&p.to_ascii_lowercase()))
            .cloned()
            .collect();
        if missing.is_empty() {
            return;
        }
        let mut fixes = find_disabled_mods_for_save_plugins(&missing, &self.mod_rows, &self.row_plugins);
        fixes.retain(|(name, _)| !self.mod_missing.contains(&name.to_ascii_lowercase()));
        if fixes.is_empty() {
            return;
        }
        let tooltip = fixes
            .iter()
            .map(|(name, plugins)| format!("{name}: {}", plugins.join(", ")))
            .collect::<Vec<_>>()
            .join("\n");
        let label = format!("Fix Mods (enable {})", fixes.len());
        if ui
            .add_enabled(!mo2_read_only(), theme::button(theme::Kind::Regular, label))
            .on_hover_text(tooltip)
            .clicked()
        {
            self.enable_save_mods(&fixes);
        }
    }

    fn enable_save_mods(&mut self, fixes: &[(String, Vec<String>)]) {
        if mo2_read_only() || self.mods.is_none() {
            return;
        }
        let mut enabled = 0;
        for (name, required) in fixes {
            let Some(index) = self
                .mod_rows
                .iter()
                .position(|r| !r.on && !r.separator && r.name == *name)
            else {
                continue;
            };
            self.set_mod_on(index, true);
            // The usual toggle can restore a remembered subset that omits a saved plugin.
            if let Some(list) = &mut self.mods {
                list.add_new(required);
                for entry in &mut list.entries {
                    if required.iter().any(|p| p.eq_ignore_ascii_case(&entry.name)) {
                        entry.active = true;
                    }
                }
            }
            enabled += 1;
        }
        self.mods_dirty = true;
        self.refresh_plugin_notes();
        self.message = Some((format!("Enabled {enabled} mods for this save."), false));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Location {
        let root = std::env::temp_dir().join(format!("nvf-ini-{}-{name}", std::process::id()));
        let dir = root.join("profiles").join("Default");
        fs::create_dir_all(&dir).unwrap();
        Location { root, dir }
    }

    #[test]
    fn profile_and_home_ini_round_trip() {
        let mut location = fixture("roundtrip");
        for file in FILES {
            assert_eq!(location.read(file, None).unwrap(), "");
            location.save(file, "[General]\r\nname=ä\r\n", None, false).unwrap();
            assert_eq!(location.read(file, None).unwrap(), "[General]\r\nname=ä\r\n");
        }
        location.dir = location.root.clone();
        assert_eq!(location.read(FILES[0], None).unwrap(), "");
        location.save(FILES[0], "home", None, false).unwrap();
        assert_eq!(location.read(FILES[0], None).unwrap(), "home");
        fs::remove_dir_all(location.root).unwrap();
    }

    #[test]
    fn refuses_oversized_invalid_and_read_only_without_truncation() {
        let location = fixture("limits");
        let file = FILES[0];
        let path = location.dir.join(file);
        location.save(file, &"a".repeat(LIMIT), None, false).unwrap();
        assert_eq!(location.read(file, None).unwrap().len(), LIMIT);
        assert!(location.save(file, &"a".repeat(LIMIT + 1), None, false).is_err());
        let mo2 = mods_warning::mo2_start(false, std::iter::once("--mo2".into()));
        assert!(location.save(file, "changed", None, mo2).is_err());
        assert_eq!(fs::read(&path).unwrap(), vec![b'a'; LIMIT]);
        for bytes in [vec![0xff], vec![b'a'; LIMIT + 1]] {
            fs::write(&path, &bytes).unwrap();
            assert!(location.read(file, None).is_err());
            assert!(location.save(file, "changed", None, false).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
        fs::remove_dir_all(location.root).unwrap();
    }

    #[test]
    fn refuses_game_documents_external_profiles_and_existing_temp() {
        let location = fixture("guards");
        let file = FILES[0];
        let game = GameInstall {
            root: location.root.clone(),
            data: location.root.join("Data"),
        };
        assert!(location.read(file, Some(&game)).is_err());
        assert!(location.save(file, "changed", Some(&game), false).is_err());
        let documents = location.root.join("My Games").join("FalloutNV");
        fs::create_dir_all(&documents).unwrap();
        let unsafe_home = Location {
            root: documents.clone(),
            dir: documents,
        };
        assert!(unsafe_home.save(file, "changed", None, false).is_err());
        let external = Location {
            root: location.root.clone(),
            dir: location.root.join("other"),
        };
        fs::create_dir(&external.dir).unwrap();
        assert!(external.save(file, "changed", None, false).is_err());
        let temp = location.dir.join(format!(".{file}.{}.tmp", std::process::id()));
        fs::write(&temp, "keep").unwrap();
        assert!(location.save(file, "changed", None, false).is_err());
        assert_eq!(fs::read_to_string(temp).unwrap(), "keep");
        assert!(!location.dir.join(file).exists());
        fs::remove_dir_all(location.root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn refuses_links_at_each_level_even_inside_home() {
        use std::os::unix::fs::symlink;
        let location = fixture("links");
        let file = FILES[0];
        let path = location.dir.join(file);
        fs::write(&path, "original").unwrap();
        for node in [&path, &location.dir, &location.root.join("profiles"), &location.root] {
            let real = node.with_extension("real");
            fs::rename(node, &real).unwrap();
            symlink(&real, node).unwrap();
            assert!(location.read(file, None).is_err());
            assert!(location.save(file, "changed", None, false).is_err());
            fs::remove_file(node).unwrap();
            fs::rename(real, node).unwrap();
        }
        assert_eq!(fs::read_to_string(path).unwrap(), "original");
        fs::remove_dir_all(location.root).unwrap();
    }

    #[test]
    fn groups_missing_plugins_by_disabled_provider_in_list_order() {
        let row = |name: &str, on, separator| ModRow {
            name: name.into(),
            on,
            separator,
            locked: false,
            colour: None,
            collapsed: false,
        };
        let rows = [
            row("Z", false, false),
            row("Active", true, false),
            row("Divider", false, true),
            row("A", false, false),
        ];
        let mut providers = HashMap::new();
        for row in &rows {
            providers.insert(row.name.clone(), vec!["one.esp".into()]);
        }
        providers.get_mut("Z").unwrap().push("two.esm".into());
        let missing = [
            "ONE.esp".into(),
            "Two.esm".into(),
            "one.ESP".into(),
            "absent.esp".into(),
        ];
        assert_eq!(
            find_disabled_mods_for_save_plugins(&missing, &rows, &providers),
            vec![
                ("Z".into(), vec!["ONE.esp".into(), "Two.esm".into()]),
                ("A".into(), vec!["ONE.esp".into()])
            ]
        );
    }
}
