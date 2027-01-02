//! Mods page profile management, folder validation, and list serialization.

use super::super::*;

/// The side file of a profile's locked mods, beside its `modlist.txt` (MO2 has no lock mark).
pub(in crate::app) const PROFILE_LOCKS: &str = "locks.txt";

/// What a right-click on a profile asked for.
pub(in crate::app) enum ProfileAct {
    Open,
    Duplicate,
    Rename,
    DeleteAsk,
}

/// Whether `path` is `root` or inside it, for refusing a write there. A path that does not
/// exist yet is judged by its nearest existing folder; one that cannot be judged (the rest
/// climbs out with `..`, or `root` cannot be resolved while the paths match as written)
/// counts as inside, so the write is refused (#4589, STRCMP-003).
pub(in crate::app) fn dir_is_under(path: &Path, root: &Path) -> bool {
    if root.as_os_str().is_empty() {
        return false;
    }
    match (resolve_existing(path), root.canonicalize()) {
        (Some(path), Ok(root)) => path == root || path.starts_with(&root),
        (None, Ok(_)) => true,
        (_, Err(_)) => path.starts_with(root),
    }
}

pub(in crate::app) fn check_lists_writable(mo2: bool) -> Result<(), String> {
    if mo2 {
        return Err("Lists and profiles are read-only under MO2.".into());
    }
    Ok(())
}

impl App {
    pub(in crate::app) fn ask_new_profile(&mut self) {
        self.save_as_profile();
    }

    pub(in crate::app) fn profile_menu(ui: &mut egui::Ui, owned: bool, act: &mut Option<ProfileAct>) {
        if ui.add(theme::button(theme::Kind::Regular, "Open folder")).clicked() {
            *act = Some(ProfileAct::Open);
            ui.close();
        }
        if ui.add_enabled(owned, theme::button(theme::Kind::Regular, "Duplicate")).on_hover_text("Copies the four list files. A dropped folder is left as it was.").clicked() {
            *act = Some(ProfileAct::Duplicate);
            ui.close();
        }
        if ui.add_enabled(owned, theme::button(theme::Kind::Regular, "Rename to the typed name")).on_hover_text("Uses the name in the box. A dropped folder is left as it was.").clicked() {
            *act = Some(ProfileAct::Rename);
            ui.close();
        }
        if ui.add_enabled(owned, theme::button(theme::Kind::Regular, "Delete…")).on_hover_text("Removes this profile folder. Mod folders stay.").clicked() {
            *act = Some(ProfileAct::DeleteAsk);
            ui.close();
        }
    }

    pub(in crate::app) fn run_profile_act(&mut self, act: ProfileAct) {
        match act {
            ProfileAct::Open => self.open_picked_profile(),
            ProfileAct::Duplicate => self.duplicate_picked_profile(),
            ProfileAct::Rename => self.rename_picked_profile(),
            ProfileAct::DeleteAsk => {
                if self.profile_pick.is_some() {
                    self.profile_delete_ask = true;
                }
            }
        }
    }

    pub(in crate::app) fn profile_row(&mut self, ui: &mut egui::Ui) {
        let writable = !mods::mo2_read_only();
        let rows: Vec<(String, bool)> = self.profile_choices.iter().map(|(n, p)| (n.clone(), self.profile_owned(p))).collect();
        let pick_owned = self.profile_pick.as_ref().and_then(|n| rows.iter().find(|(name, _)| name == n).map(|(_, owned)| *owned)).unwrap_or(false);
        let mut act: Option<ProfileAct> = None;
        let mut target: Option<String> = None;
        let block = ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 2.0;
            let heading = ui.add(egui::Label::new(RichText::new("Profiles").small().color(theme::p().accent_text)).sense(Sense::click()));
            heading.on_hover_text("Pick a profile in the list below; right-click one for the rest.").context_menu(|ui| Self::profile_menu(ui, pick_owned, &mut act));
            ui.horizontal_wrapped(|ui| {
                let name_w = (ui.available_width() - 120.0).clamp(80.0, 420.0);
                let name_edit = ui.add(theme::text_line(&mut self.profile_name).hint_text("Name this profile").desired_width(name_w));
                if writable && name_edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    self.ask_new_profile();
                }
                if ui.add_enabled(writable, theme::button(theme::Kind::Regular, "Add profile")).on_hover_text("Saves this mod list and load order under that name, in the profiles folder next to mods. Nothing is copied into Data.").clicked() {
                    self.ask_new_profile();
                }
            });
            if let Some(name) = self.profile_replace.clone() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{name} already has a mod list.")).small().color(theme::p().bad));
                    if ui.add_enabled(writable, theme::button(theme::Kind::Regular, "Replace")).clicked() {
                        self.write_profile_named(&name);
                    }
                    if ui.add(theme::button(theme::Kind::Regular, "Cancel")).clicked() {
                        self.profile_replace = None;
                    }
                });
            }
            // The Profile tab has the room for a list: a left click picks a profile, a double
            // click loads it, and the buttons under it act on the picked one (right-click too).
            if self.profile_choices.is_empty() {
                ui.label(RichText::new("No profiles yet. Name one above and press Add profile.").small().color(theme::p().weak));
            }
            let mut load = false;
            for (name, owned) in &rows {
                let resp = ui.add(theme::selectable(theme::Kind::Regular,self.profile_pick.as_deref() == Some(name.as_str()), name));
                if resp.clicked() {
                    self.profile_pick = Some(name.clone());
                    self.profile_name = name.clone();
                    self.profile_delete_ask = false;
                }
                if resp.double_clicked() {
                    load = true;
                }
                let item_name = name.clone();
                let item_owned = *owned;
                resp.on_hover_text("Click to pick, double-click to load. Right-click for the rest.").context_menu(|ui| {
                    target = Some(item_name);
                    Self::profile_menu(ui, item_owned, &mut act);
                });
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let picked = self.profile_pick.is_some();
                if ui.add_enabled(picked, theme::button(theme::Kind::Regular, "Load")).on_hover_text("Puts that profile's mod list and load order on the page. Files stay in the mods folder.").clicked() {
                    load = true;
                }
                if ui.add_enabled(picked, theme::button(theme::Kind::Regular, "Open folder")).clicked() {
                    act = Some(ProfileAct::Open);
                }
                if ui.add_enabled(pick_owned, theme::button(theme::Kind::Regular, "Duplicate")).on_hover_text("Copies the four list files. A dropped folder is left as it was.").clicked() {
                    act = Some(ProfileAct::Duplicate);
                }
                if ui.add_enabled(pick_owned, theme::button(theme::Kind::Regular, "Rename to the typed name")).on_hover_text("Uses the name in the box. A dropped folder is left as it was.").clicked() {
                    act = Some(ProfileAct::Rename);
                }
                if ui.add_enabled(pick_owned, theme::button(theme::Kind::Regular, "Delete…")).on_hover_text("Removes this profile folder. Mod folders stay.").clicked() {
                    act = Some(ProfileAct::DeleteAsk);
                }
            });
            if load && target.is_none() && act.is_none() {
                self.load_chosen_profile();
            }
            if let Some(name) = target.take() {
                self.profile_pick = Some(name);
            }
            if let Some(act) = act.take() {
                self.run_profile_act(act);
            }
            if self.profile_delete_ask {
                let name = self.profile_pick.clone().unwrap_or_default();
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Delete profile {name}?")).small().color(theme::p().bad));
                    if ui.add(theme::button(theme::Kind::Regular, "Delete")).clicked() {
                        self.delete_picked_profile();
                    }
                    if ui.add(theme::button(theme::Kind::Regular, "Cancel")).clicked() {
                        self.profile_delete_ask = false;
                    }
                });
            }
        });
        self.profile_rect = block.response.rect;
    }

    /// Writes the open profile when one is open. Otherwise only the launcher home lists. Data is not linked.
    pub(in crate::app) fn save_open_profile(&mut self) {
        if let Err(error) = check_lists_writable(mods::mo2_read_only()) {
            self.message = Some((error, true));
            return;
        }
        if let Some(active) = self.active_profile.clone() {
            let Some((name, _)) = self.home.as_ref().and_then(|home| {
                mods::resolve_owned_profile(home, Some(&active), &self.profile_choices, false)
            }) else {
                self.list_save_failed = true;
                self.mods_dirty = true;
                self.message = Some((format!("Cannot safely save active profile {active}."), true));
                return;
            };
            self.write_profile_named(&name);
            return;
        }
        let result = self.mods.as_ref().ok_or_else(|| "Missing plugin list".to_owned())
            .and_then(|list| self.write_home_lists(&self.mod_rows, list));
        match result {
            Ok(()) => {
                self.mark_lists_saved();
                self.message = Some(("Lists saved in the launcher home.".into(), false));
            }
            Err(error) => {
                self.list_save_failed = true;
                self.mods_dirty = true;
                self.message = Some((error, true));
            }
        }
    }

    pub(in crate::app) fn save_as_profile(&mut self) {
        if let Err(error) = check_lists_writable(mods::mo2_read_only()) {
            self.message = Some((error, true));
            return;
        }
        let name = match Self::profile_folder_name(&self.profile_name) {
            Ok(name) => name,
            Err(e) => {
                self.message = Some((e, true));
                return;
            }
        };
        let Some(home) = self.home.clone() else {
            self.message = Some(("No home folder yet.".into(), true));
            return;
        };
        let dir = home.root.join("profiles").join(&name);
        if dir.join("modlist.txt").is_file() && self.profile_replace.as_deref() != Some(name.as_str()) {
            self.profile_replace = Some(name);
            return;
        }
        self.write_profile_named(&name);
    }

    pub(in crate::app) fn write_profile_named(&mut self, name: &str) {
        self.save_named(name, mods::mo2_read_only());
    }

    fn save_named(&mut self, name: &str, mo2: bool) {
        if let Err(error) = check_lists_writable(mo2) {
            self.message = Some((error, true));
            return;
        }
        let Some(home) = self.home.clone() else {
            self.message = Some(("No home folder yet.".into(), true));
            return;
        };
        if self.mod_rows.is_empty() && self.mods.as_ref().is_none_or(|list| list.entries.is_empty()) {
            self.message = Some(("Nothing to save.".into(), true));
            return;
        }
        let parent = home.root.join("profiles");
        let dir = parent.join(name);
        if self.profile_dir_refused(&dir, &home) {
            return;
        }
        if dir.exists() && !self.profile_owned(&dir) {
            self.message = Some(("That profile is only read. It was not written.".into(), true));
            return;
        }
        self.list_save_failed = true;
        self.mods_dirty = true;
        if let Err(error) = self.store_named_lists(&dir) {
            self.message = Some((error, true));
            return;
        }
        self.profile_name = name.to_string();
        self.profile_choices = Self::profile_folders(&parent);
        self.profile_pick = Some(name.to_string());
        self.active_profile = Some(name.to_string());
        self.reset_tweak_warnings();
        self.profile_replace = None;
        self.mark_lists_saved();
        self.remember_profile(name);
        self.log_mod(&format!("saved profile {name}"));
        self.message = Some((format!("Saved profile {name} next to the mods folder. Nothing was copied into Data."), false));
        self.update_profile_tweaks();
    }

    pub(in crate::app) fn dir_is_under(&self, path: &Path, root: &Path) -> bool {
        dir_is_under(path, root)
    }

    /// True when `path` is the original game's documents folder, or inside it.
    pub(in crate::app) fn under_original_documents(path: &Path) -> bool {
        let parts: Vec<String> = path.components().map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase()).collect();
        parts.windows(2).any(|pair| pair[0] == "my games" && pair[1] == "falloutnv")
    }

    /// The mod folder named `name`: beside the profile, in the mods folder, or inside a folder there.
    pub(in crate::app) fn find_mod_dir(profile_dir: &Path, name: &str, home_mods: Option<&Path>) -> Option<PathBuf> {
        let mut found = Vec::new();
        if let Some(mods) = home_mods {
            // The first place looked at, before the folder is listed for the others: a long
            // profile asks this for every row, and almost every mod is right here.
            let direct = mods.join(name);
            if direct.is_dir() {
                return Some(direct);
            }
            if let Ok(rd) = std::fs::read_dir(mods) {
                // A dot folder is never a mod or a group of mods (the install staging folder).
                for entry in rd.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')) {
                    found.push(entry.path().join(name));
                }
            }
        }
        if let Some(instance) = profile_dir.parent().and_then(|p| p.parent()) {
            if let Some(dir) = Self::instance_subdir(instance, "mod_directory", "mods") {
                found.push(dir.join(name));
            }
            found.push(instance.join("mods").join(name));
        }
        found.into_iter().find(|p| p.is_dir())
    }

    pub(in crate::app) fn profile_folders(root: &Path) -> Vec<(String, PathBuf)> {
        let mut dirs = vec![root.to_path_buf(), root.join("profiles")];
        if let Some(extra) = Self::profiles_dir_from_settings(root) {
            dirs.push(extra);
        }
        let mut found = Vec::new();
        let mut seen = HashSet::new();
        for dir in dirs {
            if dir.join("modlist.txt").is_file() && seen.insert(dir.clone()) {
                let label = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "profile".into());
                found.push((label, dir));
                continue;
            }
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for entry in rd.flatten() {
                let path = entry.path();
                if path.is_dir() && path.join("modlist.txt").is_file() && seen.insert(path.clone()) {
                    found.push((entry.file_name().to_string_lossy().into_owned(), path));
                }
            }
        }
        found.sort_by_key(|row| row.0.to_ascii_lowercase());
        found
    }

    pub(in crate::app) fn profiles_dir_from_settings(root: &Path) -> Option<PathBuf> {
        let rd = std::fs::read_dir(root).ok()?;
        for entry in rd.flatten() {
            let path = entry.path();
            if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("ini")) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let Some(raw) = Self::ini_setting(&text, "Settings", "profiles_directory") else { continue };
            let raw = raw.replace("%BASE_DIR%", &root.to_string_lossy());
            let dir = PathBuf::from(&raw);
            let dir = if dir.is_absolute() { dir } else { root.join(dir) };
            if dir.is_dir() {
                return Some(dir);
            }
        }
        None
    }

    pub(in crate::app) fn ini_setting(text: &str, section: &str, key: &str) -> Option<String> {
        let mut here = false;
        for line in text.lines() {
            let t = line.trim();
            if let Some(name) = t.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                here = name.eq_ignore_ascii_case(section);
                continue;
            }
            if !here {
                continue;
            }
            let Some((k, v)) = t.split_once('=') else { continue };
            if !k.trim().eq_ignore_ascii_case(key) {
                continue;
            }
            let v = v.trim();
            let v = v.strip_prefix("@ByteArray(").and_then(|s| s.strip_suffix(')')).unwrap_or(v);
            return Some(v.replace("\\\\", "\\"));
        }
        None
    }

    /// A profile's rows, separators included, the winning folder last on the page. `locks`
    /// is its lock side file's text.
    pub(in crate::app) fn profile_page_rows(text: &str, locks: &str) -> Vec<ModRow> {
        let mut rows = fnv_install::mod_order::read_modlist(text);
        fnv_install::mod_order::apply_side_file(&mut rows, locks);
        rows
    }

    pub(in crate::app) fn lists_text(&self) -> String {
        let mods = format!("{}{}", Self::modlist_text(&self.mod_rows), Self::locks_text(&self.mod_rows));
        let (plugins_text, order) = Self::plugin_list_text(self.mods.as_ref());
        let archives = self.profile_archives.join("\n");
        format!("{mods}\n{plugins_text}\n{order}\n{}\n{archives}", self.profile_note)
    }

    pub(in crate::app) fn remember_profile(&mut self, name: &str) {
        self.set_launcher_key("Profile", name);
    }

    /// Reads the profile folders again. Returns the open profile's name when its folder went
    /// away, after closing it so that nothing recreates it.
    pub(in crate::app) fn refresh_profile_list(&mut self) -> Option<String> {
        let root = self.home.as_ref()?.root.join("profiles");
        // By the path as written: a folder that is gone cannot be resolved on disk.
        let mine = |path: &Path| path.starts_with(&root);
        // Lists read from a dropped folder are not the launcher's own: left as they are.
        if !self.profile_choices.is_empty() && !self.profile_choices.iter().any(|(_, path)| mine(path)) {
            return None;
        }
        let dir = self.picked_profile_dir().filter(|dir| mine(dir));
        self.refresh_owned_profiles();
        if self.active_profile.is_some() && !self.owned_profile_open() {
            self.active_profile = None;
            self.reset_tweak_warnings();
            self.remember_profile("");
        }
        if dir?.join("modlist.txt").is_file() {
            return None;
        }
        self.profile_delete_ask = false;
        self.profile_replace = None;
        self.profile_pick.take()
    }

    /// A mod list as on and off folders. Separators are skipped. The test reads a saved profile this way.
    #[allow(dead_code)]
    pub(in crate::app) fn profile_mod_rows(text: &str) -> Vec<(String, bool)> {
        fnv_install::mod_order::read_modlist(text).into_iter().filter(|r| !r.separator).map(|r| (r.name, r.on)).collect()
    }

    pub(in crate::app) fn profile_plugin_names(text: &str) -> Vec<String> {
        let mut names = Vec::new();
        for line in text.lines() {
            let t = line.trim().trim_start_matches('\u{feff}');
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            let name = t.strip_prefix('*').unwrap_or(t).trim();
            if name.is_empty() || names.iter().any(|n: &String| n.eq_ignore_ascii_case(name)) {
                continue;
            }
            names.push(name.to_string());
        }
        names
    }

    /// A profile folder name: one plain name, not a path.
    pub(in crate::app) fn profile_folder_name(raw: &str) -> Result<String, String> {
        let name = raw.trim();
        let bad = name.is_empty()
            || name.len() > 80
            || name.starts_with('.')
            || name.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'));
        if bad {
            return Err(if name.is_empty() { "Name the profile first.".into() } else { "That profile name cannot be used.".into() });
        }
        Ok(name.to_string())
    }

    /// True when `dir` is a real folder under `profiles_root`, not the root itself.
    pub(in crate::app) fn profile_is_under(dir: &Path, profiles_root: &Path) -> bool {
        match (dir.canonicalize(), profiles_root.canonicalize()) {
            (Ok(dir), Ok(root)) => dir != root && dir.starts_with(&root),
            _ => false,
        }
    }

    /// Copies the four list files (the three lists and the locks). Any other file stays where it was.
    pub(in crate::app) fn copy_profile_lists(from: &Path, to: &Path) -> Result<(), String> {
        if to.exists() {
            return Err("That profile is already there.".into());
        }
        std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
        let mut any = false;
        for file_name in ["modlist.txt", "plugins.txt", "loadorder.txt", PROFILE_LOCKS] {
            let src = from.join(file_name);
            if !src.is_file() {
                continue;
            }
            std::fs::copy(&src, to.join(file_name)).map_err(|e| format!("{}: {e}", src.display()))?;
            any |= file_name != PROFILE_LOCKS;
        }
        if !any {
            let _ = std::fs::remove_dir_all(to);
            return Err("That profile has no lists.".into());
        }
        Ok(())
    }

    /// Removes a profile folder. A link is not followed.
    pub(in crate::app) fn remove_profile_dir(dir: &Path) -> Result<(), String> {
        let meta = std::fs::symlink_metadata(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        if meta.file_type().is_symlink() {
            return Err("That profile is a link. It was not deleted.".into());
        }
        std::fs::remove_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))
    }

    pub(in crate::app) fn replace_list_files(
        files: Vec<(PathBuf, String)>,
        history: Option<&Path>,
        game: Option<&GameInstall>,
    ) -> Result<(), String> {
        use std::fs;
        // Snapshot the complete set before history or any list replacement. A missing
        // file needs removal during rollback, while an empty file needs restoring.
        let mut originals = Vec::new();
        for (path, _) in &files {
            mods::check_atomic_target(path, game)?;
            let previous = match fs::read(path) {
                Ok(bytes) => Some(bytes),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(format!("{}: {e}", path.display())),
            };
            originals.push(previous);
        }
        if let Some(dir) = history {
            mods::check_not_link_node(&dir.join("history"), true, false)?;
            crate::modlist::keep_history(dir, 5)?;
        }
        for (index, (path, body)) in files.iter().enumerate() {
            if let Err(mut error) = mods::write_file_atomic(path, body.as_bytes(), game) {
                for ((prior, _), bytes) in files[..index].iter().zip(&originals).rev() {
                    let restored = match bytes {
                        Some(bytes) => mods::write_file_atomic(prior, bytes, game),
                        None => fs::remove_file(prior).map_err(|e| format!("{}: {e}", prior.display())),
                    };
                    if let Err(reason) = restored {
                        error.push_str(&format!(" Rollback failed: {reason}"));
                    }
                }
                return Err(error);
            }
        }
        Ok(())
    }

    fn store_named_lists(&self, dir: &Path) -> Result<(), String> {
        let game = self.game();
        let mut files = match &self.mods {
            Some(list) => self.home_list_files(&self.mod_rows, list)?,
            None => Vec::new(),
        };
        for (path, _) in &files {
            mods::check_atomic_target(path, game.as_ref())?;
        }
        mods::check_not_link_node(dir.parent().ok_or("Missing profiles folder")?, true, false)?;
        let existed = mods::check_not_link_node(dir, true, false)?;
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        files.extend(Self::profile_list_files(dir, &self.mod_rows, self.mods.as_ref()));
        files.extend(self.profile_side_files(dir));
        let result = self.replace_lists(files, (existed && dir.join("modlist.txt").is_file()).then_some(dir));
        if result.is_err() && !existed {
            let _ = std::fs::remove_dir(dir);
        }
        result
    }

    pub(in crate::app) fn profile_list_files(dir: &Path, rows: &[ModRow], list: Option<&plugins::PluginList>) -> Vec<(PathBuf, String)> {
        let (plugins_text, order_text) = Self::plugin_list_text(list);
        vec![
            (dir.join("modlist.txt"), Self::modlist_text(rows)),
            (dir.join("plugins.txt"), plugins_text),
            (dir.join("loadorder.txt"), order_text),
            (dir.join(PROFILE_LOCKS), Self::locks_text(rows)),
        ]
    }

    /// Writes the three list files and the lock side file. An existing profile keeps every other file. Returns whether the lists replaced older ones.
    pub(in crate::app) fn write_profile_lists(dir: &Path, rows: &[ModRow], list: Option<&plugins::PluginList>) -> Result<bool, String> {
        check_lists_writable(mods::mo2_read_only())?;
        let existed = mods::check_not_link_node(dir, true, false)?;
        let replaced = existed && dir.join("modlist.txt").is_file();
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let files = Self::profile_list_files(dir, rows, list);
        let result = Self::replace_list_files(files, None, None);
        if result.is_err() && !existed {
            let _ = std::fs::remove_dir(dir);
        }
        result.map(|()| replaced)
    }

    /// The rows in MO2's `modlist.txt` form (`fnv_install::mod_order`).
    pub(in crate::app) fn modlist_text(rows: &[ModRow]) -> String {
        fnv_install::mod_order::modlist_text(rows)
    }

    /// The locked mods, for the side file beside a list.
    pub(in crate::app) fn locks_text(rows: &[ModRow]) -> String {
        fnv_install::mod_order::locks_text(rows)
    }

    pub(in crate::app) fn plugin_list_text(list: Option<&plugins::PluginList>) -> (String, String) {
        let mut active = String::new();
        let mut order = String::new();
        let Some(list) = list else { return (active, order) };
        for entry in &list.entries {
            if entry.name.is_empty() || entry.name.contains('/') || entry.name.contains('\\') {
                continue;
            }
            order.push_str(&entry.name);
            order.push('\n');
            if entry.active {
                active.push('*');
                active.push_str(&entry.name);
                active.push('\n');
            }
        }
        (active, order)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mo2_refuses_named_save_before_history_home_or_profile_changes() {
        let home = EngineHome::new(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        let dir = home.root.join("profiles/A");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("modlist.txt"), "+Before").unwrap();
        std::fs::write(home.plugins_file(), "Before.esp").unwrap();
        let mut app = App::initial_state(Some(home.clone()));
        app.mods = App::profile_plugin_list("After.esp", "After.esp", None);
        app.save_named("A", true);
        assert!(app.message.as_ref().unwrap().1);
        assert_eq!(std::fs::read(home.plugins_file()).unwrap(), b"Before.esp");
        assert!(!home.root.join("mod-order.txt").exists());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        assert_eq!(std::fs::read(dir.join("modlist.txt")).unwrap(), b"+Before");
        app.save_named("New", true);
        assert!(!home.root.join("profiles/New").exists());
        std::fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn save_open_profile_refuses_deleted_or_symlinked_active_profile() {
        let home = EngineHome::new(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        let dir = home.root.join("profiles/MyProfile");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("modlist.txt"), "+Before\n").unwrap();
        let order = home.root.join("mod-order.txt");
        std::fs::write(home.plugins_file(), "Before.esp\n").unwrap();
        std::fs::write(&order, "+Before\n").unwrap();
        let mut app = App::initial_state(Some(home.clone()));
        app.active_profile = Some("MyProfile".into());
        app.profile_choices = vec![("MyProfile".into(), dir.clone())];
        app.mods = App::profile_plugin_list("After.esp", "After.esp", None);
        app.mod_rows = vec![ModRow::module("After", true)];
        app.saved_lists = app.lists_text();

        std::fs::remove_dir_all(&dir).unwrap();
        app.save_open_profile();
        assert!(app.list_save_failed && app.mods_dirty);
        assert_eq!(
            app.message.as_ref(),
            Some(&("Cannot safely save active profile MyProfile.".to_string(), true))
        );
        assert_eq!(std::fs::read(home.plugins_file()).unwrap(), b"Before.esp\n");
        assert_eq!(std::fs::read(&order).unwrap(), b"+Before\n");
        assert!(app.ready_to_start(false).is_none());
        assert!(app.message.as_ref().unwrap().0.contains("not started"));

        #[cfg(unix)]
        {
            let other = home.root.join("profiles/Other");
            std::fs::create_dir_all(&other).unwrap();
            std::fs::write(other.join("modlist.txt"), "+Other\n").unwrap();
            std::os::unix::fs::symlink(&other, &dir).unwrap();
            app.list_save_failed = false;
            app.mods_dirty = false;
            app.saved_lists = app.lists_text();
            app.message = None;
            app.save_open_profile();
            assert!(app.list_save_failed && app.mods_dirty);
            assert_eq!(
                app.message.as_ref(),
                Some(&("Cannot safely save active profile MyProfile.".to_string(), true))
            );
            assert_eq!(std::fs::read(home.plugins_file()).unwrap(), b"Before.esp\n");
            assert_eq!(std::fs::read(&order).unwrap(), b"+Before\n");
            assert_eq!(std::fs::read(other.join("modlist.txt")).unwrap(), b"+Other\n");
            assert!(app.ready_to_start(false).is_none());
            assert!(app.message.as_ref().unwrap().0.contains("not started"));
        }
        std::fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn failed_save_with_unchanged_rows_blocks_ready_to_start() {
        let home = EngineHome::new(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        let dir = home.root.join("profiles/MyProfile");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("modlist.txt"), "+Before\n").unwrap();
        let mut app = App::initial_state(Some(home.clone()));
        app.active_profile = Some("MyProfile".into());
        app.profile_choices = vec![("MyProfile".into(), dir.clone())];
        app.mods = App::profile_plugin_list("Example.esp", "Example.esp", None);
        app.mod_rows = vec![ModRow::module("Before", true)];
        app.save_open_profile();
        assert!(!app.list_save_failed && !app.mods_dirty && !app.page_unsaved());

        std::fs::remove_file(home.plugins_file()).unwrap();
        std::fs::create_dir(home.plugins_file()).unwrap();

        app.save_open_profile();
        assert!(app.list_save_failed && app.mods_dirty && app.page_unsaved());
        assert!(app.ready_to_start(false).is_none());
        assert!(app.message.as_ref().unwrap().0.contains("not started"));

        app.list_save_failed = false;
        app.mods_dirty = false;
        app.saved_lists = app.lists_text();
        assert!(!app.page_unsaved());
        app.save_named("MyProfile", false);
        assert!(app.list_save_failed && app.mods_dirty && app.page_unsaved());
        assert!(app.ready_to_start(false).is_none());
        assert!(app.message.as_ref().unwrap().0.contains("not started"));

        app.active_profile = None;
        app.list_save_failed = false;
        app.mods_dirty = false;
        app.saved_lists = app.lists_text();
        assert!(!app.page_unsaved());
        app.save_open_profile();
        assert!(app.list_save_failed && app.mods_dirty && app.page_unsaved());
        assert!(app.ready_to_start(false).is_none());
        assert!(app.message.as_ref().unwrap().0.contains("not started"));

        std::fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn rejected_new_profile_save_leaves_no_empty_folder() {
        let home = EngineHome::new(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        std::fs::create_dir_all(home.root.join("profiles")).unwrap();
        std::fs::create_dir(home.plugins_file()).unwrap();
        let mut app = App::initial_state(Some(home.clone()));
        app.mods = App::profile_plugin_list("Example.esp", "Example.esp", None);
        app.mod_rows = vec![ModRow::module("ModA", true)];
        app.save_named("NewProfile", false);
        assert!(app.message.as_ref().unwrap().1);
        assert!(app.list_save_failed && app.mods_dirty);
        assert!(!home.root.join("profiles/NewProfile").exists());
        std::fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn write_profile_lists_preserves_existing_lists_when_target_rejected() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("modlist.txt"), "+Old\n").unwrap();
        std::fs::create_dir(dir.join("plugins.txt")).unwrap();
        let rows = vec![ModRow::module("New", true)];
        let list = App::profile_plugin_list("Example.esp", "Example.esp", None);
        assert!(App::write_profile_lists(&dir, &rows, list.as_ref()).is_err());
        assert_eq!(std::fs::read(dir.join("modlist.txt")).unwrap(), b"+Old\n");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
