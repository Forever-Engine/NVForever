//! Mods page plugin column, load/rescan orchestration, master checks, and origin lookups (`#7235` X1b).

use super::super::*;
use super::jobs::{ModScanJob, ScriptScanJob};

impl App {
    pub(in crate::app) fn load_mods(&mut self) {
        self.mods_dirty = false;
        self.mod_drag = None;
        let Some(home) = self.home.clone() else { return };
        let (mods, missing, read_error, err_msg) =
            load_plugins_file_state(&home.plugins_file(), self.game().is_some(), self.plugins_file_read_error);
        self.mods = mods;
        self.plugins_file_missing = missing;
        self.plugins_file_read_error = read_error;
        if let Some(msg) = err_msg {
            self.message = Some((msg, true));
        }
        self.mod_rows = load_mod_rows(&home);
        let known: HashSet<String> = self.mod_rows.iter().map(|r| r.name.clone()).collect();
        self.mod_selected.retain_known(&known);
        let listed = std::fs::read_to_string(home.root.join("mod-order.txt")).unwrap_or_default();
        for name in Self::left_out_folders(&home.mods(), &listed, &self.not_mods_logged) {
            if self.not_mods_logged.insert(name.to_ascii_lowercase()) {
                self.log_mod(&format!("left {name} out of the mod list: a folder the game writes or an asset folder, not a mod"));
            }
        }
        self.mod_tags = std::fs::read_to_string(home.root.join(MOD_TAGS)).ok().map(|text| fnv_install::mod_tags::read_tags(&text)).unwrap_or_default();
        self.tools = std::fs::read_to_string(home.root.join(TOOLS)).ok().map(|text| tools::read_tools(&text)).unwrap_or_default();
        self.tool_acks = std::fs::read_to_string(home.root.join(TOOL_ACKS)).ok().map(|text| tools::read_acks(&text)).unwrap_or_default();
        self.saved_lists = self.lists_text();
        self.origins = plugin_origins(&self.mod_rows, &self.row_plugins, &self.loose_plugins, &self.overwrite_plugins);
    }

    pub(in crate::app) fn scan_is_obsolete(&self, started_gen: u64, started_rows_key: u64) -> bool {
        scan_result_is_obsolete(started_gen, self.mod_mutation_gen, started_rows_key, &self.mod_rows)
    }

    pub(in crate::app) fn can_auto_sync_plugins_file(&self, added: usize) -> bool {
        allow_auto_sync_plugins_file(self.plugins_file_read_error, self.plugins_file_missing, added)
    }

    pub(in crate::app) fn start_mod_scan(&mut self, show_summary: bool) {
        let Some(home) = self.home.clone() else { return };
        self.fnvtool_available = None;
        self.jobs.cancel_mod_scan();
        self.auto_scan = None;
        self.auto_wanted = false;
        let names = self.scan_names();
        let rows = self.mod_rows.clone();
        let started_gen = self.mod_mutation_gen;
        let started_rows_key = scan::mod_rows_key(&rows);
        let game = self.game();
        let home_root = home.root.clone();
        let game_data = game.as_ref().map(|g| g.data.clone());
        let progress = Arc::new(scan::ScanProgress::default());
        progress.total.store(names.len(), std::sync::atomic::Ordering::Relaxed);
        progress.set_phase("Listing mod folders…");
        let prog_bg = Arc::clone(&progress);
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let result = scan::scan_with_progress_and_rows(&home, game.as_ref(), &names, Some(&rows), true, Some(&prog_bg));
            let _ = tx.send(result);
        });
        self.jobs.mod_scan = Some(ModScanJob {
            rx,
            progress,
            show_summary,
            started: std::time::Instant::now(),
            started_gen,
            started_rows_key,
            home_root,
            game_data,
            user_cancelled: std::sync::atomic::AtomicBool::new(false),
        });
    }

    pub(in crate::app) fn poll_mod_scan(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.jobs.mod_scan else { return };
        match job.rx.try_recv() {
            Ok(mut scanned) => {
                let show_summary = job.show_summary;
                let started_gen = job.started_gen;
                let started_rows_key = job.started_rows_key;
                let job_home_root = job.home_root.clone();
                let job_game_data = job.game_data.clone();
                let user_cancelled = job.user_cancelled.load(std::sync::atomic::Ordering::Relaxed);
                let elapsed_ms = job.started.elapsed().as_millis();
                self.jobs.mod_scan = None;
                let same_target = self.home.as_ref().map(|h| &h.root) == Some(&job_home_root)
                    && self.game().map(|g| g.data) == job_game_data;
                let blocked = self.auto_refresh_blocked();
                let obsolete = self.scan_is_obsolete(started_gen, started_rows_key);
                match mod_scan_disposition(user_cancelled, scanned.cancelled, same_target, blocked, obsolete) {
                    ModScanDisposition::UserCancelled => {
                        self.message = Some(("Mod folder scan cancelled.".into(), false));
                        return;
                    }
                    ModScanDisposition::Discard => {
                        return;
                    }
                    ModScanDisposition::Defer => {
                        self.auto_wanted = true;
                        return;
                    }
                    ModScanDisposition::Restart => {
                        self.start_mod_scan(show_summary);
                        return;
                    }
                    ModScanDisposition::Apply => {}
                }
                let present = scanned.present.take();
                let before = self.mod_rows.len();
                let profile_gone = if show_summary { self.refresh_profile_list() } else { None };
                if !scanned.unread {
                    if let Some(home) = self.home.clone() {
                        let first = !home.root.join("mod-order.txt").is_file();
                        scan::add_found_rows(&mut self.mod_rows, &scanned.found, first);
                        if self.mods.is_none() && self.plugins_file_missing && !self.plugins_file_read_error && self.game().is_some() {
                            self.mods = Some(plugins::PluginList::default());
                        }
                    }
                    self.apply_scan(scanned);
                    let added = self.adopt_present(present);
                    self.keep_data_plugins();
                    self.drop_inactive_mod_plugins();
                    if let (Some(home), Some(list)) = (self.home.clone(), self.mods.as_ref()) {
                        let path = home.plugins_file();
                        if self.can_auto_sync_plugins_file(added) && guard_write(&path, self.game().as_ref()).is_ok() {
                            let _ = std::fs::create_dir_all(&home.root);
                            match write_whole(&path, list.to_text().as_bytes()) {
                                Ok(()) => self.plugins_file_missing = false,
                                Err(e) => self.message = Some((e.to_string(), true)),
                            }
                        }
                    }
                    if !show_summary {
                        self.saved_lists = self.lists_text();
                    }
                    if let Some(mod_name) = self.shot_select_mod.take() {
                        self.jump_to_mod(&mod_name);
                    }
                    if let Some(plugin_name) = self.shot_select_plugin.take() {
                        let key = plugin_name.to_ascii_lowercase();
                        self.plugin_selected.clear();
                        self.plugin_selected.insert(key.clone());
                        self.picked_plugin = Some(key);
                        self.plugin_details_open = true;
                        self.right_tab = TAB_PLUGINS;
                    }
                }
                self.log_mod(&format!("Mod scan finished in {elapsed_ms} ms"));
                if show_summary {
                    let new = self.mod_rows.len().saturating_sub(before);
                    let mut said = format!("Mod list refreshed: {new} new, {} missing.", self.mod_missing.len());
                    if let Some(name) = profile_gone {
                        said = format!("Profile {name} is gone, so no profile is open. The lists are still on the page. {said}");
                    }
                    self.message = Some((said, false));
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.jobs.mod_scan = None;
                self.message = Some(("Mod folder scan stopped unexpectedly.".into(), true));
            }
        }
    }

    /// The `mod-order.txt` lines (`listed`) left out of the mod list as not a mod
    /// (`not_a_mod_folder`) whose folder is in `mods`, skipping names already in `logged`
    /// (lower case). Names match folders ignoring ASCII case, as the layer logic in
    /// `mod_content_layers` does; a plain path join would miss `+Config` for a real `config`
    /// folder on Linux. The mods folder is read once, and only when a line is left to check.
    pub(in crate::app) fn left_out_folders(mods: &Path, listed: &str, logged: &HashSet<String>) -> Vec<String> {
        let candidates: Vec<String> = fnv_install::mod_order::read_mod_order(listed)
            .into_iter()
            .filter(|row| !row.separator && fnv_install::plugins::not_a_mod_folder(&row.name) && !logged.contains(&row.name.to_ascii_lowercase()))
            .map(|row| row.name)
            .collect();
        if candidates.is_empty() {
            return candidates;
        }
        let folders: HashSet<String> = std::fs::read_dir(mods)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().to_str().map(str::to_ascii_lowercase))
            .collect();
        candidates.into_iter().filter(|name| folders.contains(&name.to_ascii_lowercase())).collect()
    }

    pub(in crate::app) fn enter_mods(&mut self) {
        let started = std::time::Instant::now();
        self.warning.enter(self.open_dialogs());
        let gone = self.refresh_profile_list();
        // A loaded profile can differ from the home lists. Do not replace its
        // rows or active plugins with the defaults on a return to the page.
        let active = self.picked_profile_dir().is_some_and(|dir| self.profile_owned(&dir));
        if !self.profile_restored || !active {
            self.load_mods();
        }
        self.refresh_owned_profiles();
        if let Some(name) = gone {
            self.message = Some((format!("Profile {name} is gone, so no profile is open."), false));
        }
        if !self.profile_restored {
            self.profile_restored = true;
            self.restore_remembered_profile();
        }
        if !self.jobs.is_scanning() {
            self.start_mod_scan(false);
        }
        // Entering Mods already launched an authoritative full scan above; consume the
        // page-entry transition immediately so `auto_refresh()` does not queue a duplicate.
        self.was_mods = true;
        self.auto_wanted = false;
        self.log_mod(&format!("Mods page opened in {} ms", started.elapsed().as_millis()));
    }

    pub(in crate::app) fn page_unsaved(&self) -> bool {
        self.mods_dirty || (!self.saved_lists.is_empty() && self.lists_text() != self.saved_lists)
    }

    /// Writes the mod list and the load order without a profile and without the Save button.
    /// The home's `plugins.txt` and `mod-order.txt` are the default. An open profile is updated
    /// too, and still overrides that default the next time it is opened.
    pub(in crate::app) fn remember_lists(&mut self) {
        if !self.page_unsaved() || self.mods.is_none() || self.plugins_file_read_error {
            return;
        }
        if let Err(e) = self.save_mods() {
            if self.message.as_ref().map(|(m, _)| m != &e).unwrap_or(true) {
                self.message = Some((e, true));
            }
            return;
        }
        if let Some(dir) = self.picked_profile_dir() {
            if self.profile_owned(&dir) {
                let _ = Self::write_profile_lists(&dir, &self.mod_rows, self.mods.as_ref());
            }
        }
        self.mods_dirty = false;
        self.saved_lists = self.lists_text();
        self.origins = plugin_origins(&self.mod_rows, &self.row_plugins, &self.loose_plugins, &self.overwrite_plugins);
    }

    pub(in crate::app) fn restore_remembered_profile(&mut self) {
        let Some(home) = self.home.clone() else { return };
        let Some(name) = ini_get(&self.ini_text, LAUNCHER, "Profile").filter(|s| !s.is_empty()) else { return };
        let parent = home.root.join("profiles");
        self.profile_choices = Self::profile_folders(&parent);
        if !self.profile_choices.iter().any(|(n, _)| n == &name) {
            return;
        }
        self.profile_pick = Some(name.clone());
        self.profile_name = name;
        self.load_chosen_profile();
    }

    /// Plugins that belong only to mods that are off stay in the load order, unticked
    /// ([`only_in_off_folders`]). Runs right after `refresh_plugin_notes`, so `plugin_folders`
    /// holds the folders that are on now.
    pub(in crate::app) fn drop_inactive_mod_plugins(&mut self) {
        let off: HashSet<String> = self.mod_rows.iter().filter(|r| !r.on && !r.separator).map(|r| r.name.clone()).collect();
        if off.is_empty() {
            return;
        }
        let mods = self.home.as_ref().map(|h| h.mods());
        let game = self.game();
        let elsewhere = |plugin: &str| {
            self.overwrite_plugins.contains_key(plugin)
                || mods.as_ref().and_then(|m| fnv_install::child_ci(m, plugin)).is_some_and(|p| p.is_file())
                || game.as_ref().is_some_and(|g| g.data_file(plugin).is_some())
        };
        let owned = only_in_off_folders(&self.plugin_home, &off, &self.plugin_folders, elsewhere);
        let Some(list) = self.mods.as_mut() else { return };
        for entry in &mut list.entries {
            if entry.name.eq_ignore_ascii_case("FalloutNV.esm") {
                continue;
            }
            if owned.contains(&entry.name.to_ascii_lowercase()) {
                entry.active = false;
            }
        }
    }

    /// A folder that is off does not turn off a plugin already in the game Data folder.
    pub(in crate::app) fn keep_data_plugins(&mut self) {
        let Some(game) = self.game() else { return };
        let off: HashSet<String> = self.mod_rows.iter().filter(|r| !r.on).map(|r| r.name.clone()).collect();
        if off.is_empty() {
            return;
        }
        let owned: Vec<String> = self.plugin_home.iter().filter(|(_, folder)| off.contains(*folder)).map(|(plugin, _)| plugin.clone()).collect();
        let Some(list) = self.mods.as_mut() else { return };
        let mut changed = false;
        for entry in &mut list.entries {
            let key = entry.name.to_ascii_lowercase();
            if entry.active || !owned.iter().any(|n| n == &key) {
                continue;
            }
            if game.data_file(&entry.name).is_some() {
                entry.active = true;
                changed = true;
            }
        }
        if changed {
            self.mods_dirty = true;
            self.message = Some(("Plugins already in the game Data folder were left on. Save to keep that.".into(), false));
        }
    }

    /// A plugin whose file is not in Data and not under the mods folder is taken off
    /// the list. FalloutNV.esm stays. An empty scan removes nothing.
    pub(in crate::app) fn drop_gone_plugins(&mut self) {
        let unread = self.home.as_ref().is_some_and(|home| home.mods().exists() && crate::modlist::mod_folders(&home.mods()).is_none());
        if self.mods_present.is_empty() || unread {
            return;
        }
        let Some(list) = self.mods.as_mut() else { return };
        let before = list.entries.len();
        list.entries.retain(|e| {
            let key = e.name.to_ascii_lowercase();
            key == "falloutnv.esm" || self.mods_present.contains(&key) || self.kept_plugins.contains(&key) || self.plugin_home.contains_key(&key)
        });
        let gone = before - list.entries.len();
        if gone > 0 {
            self.mods_dirty = true;
            self.message = Some((format!("Removed {gone} plugins whose files are gone. Save to keep that."), false));
        }
    }

    pub(in crate::app) fn refresh_plugin_notes(&mut self) {
        let Some(home) = self.home.clone() else {
            self.apply_scan(scan::Scan::default());
            return;
        };
        let found = scan::scan(&home, self.game().as_ref(), &self.scan_names(), false);
        self.apply_scan(found);
    }

    pub(in crate::app) fn recompute_clashes(&mut self) {
        let rows: Vec<(String, bool)> = self.mod_rows.iter().map(|r| (r.name.clone(), r.on)).collect();
        self.clashes = clash_notes(&rows, &self.folder_files);
        self.clash_counts = self.clashes.iter().map(|(name, notes)| (name.clone(), conflict_counts(notes))).collect();
        self.refresh_cached_overlaps();
    }

    pub(in crate::app) fn script_scan_fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.scan_print.hash(&mut h);
        for row in &self.mod_rows {
            row.name.to_ascii_lowercase().hash(&mut h);
            (row.on, row.separator).hash(&mut h);
        }
        if let Some(list) = &self.mods {
            for e in &list.entries {
                e.name.to_ascii_lowercase().hash(&mut h);
                e.active.hash(&mut h);
            }
        }
        h.finish()
    }

    pub(in crate::app) fn invalidate_stale_script_scan(&mut self) {
        let fp = self.script_scan_fingerprint();
        let running_fp = self.jobs.script_scan.as_ref().map(|j| j.started_fingerprint);
        let (clear_cached, cancel_job) = script_scan_invalidation(fp, self.script_scan_fp, running_fp);
        if clear_cached {
            self.script_scan_results.clear();
            self.script_scan_fp = None;
        }
        if cancel_job {
            self.jobs.cancel_script_scan();
        }
    }

    pub(in crate::app) fn recompute_compat(&mut self) {
        self.invalidate_stale_script_scan();
        let mut out = HashMap::with_capacity(self.mod_rows.len());
        for row in &self.mod_rows {
            if row.separator {
                continue;
            }
            let files = self.folder_files.get(&row.name).map(Vec::as_slice).unwrap_or(&[]);
            let top_level = self.folder_top_level.get(&row.name).map(Vec::as_slice).unwrap_or(&[]);
            let mod_plugins = self.row_plugins.get(&row.name).map(Vec::as_slice).unwrap_or(&[]);
            let assessment = super::compat::assess_row(
                super::compat::RowInputs {
                    row_on: row.on,
                    files,
                    top_level,
                    mod_plugins,
                },
                &self.cached_overlaps,
                &self.script_scan_results,
            );
            out.insert(row.name.clone(), assessment);
        }
        self.mod_compat = out;
        self.row_cache_dirty = true;
    }

    pub(in crate::app) fn start_script_scan(&mut self, ctx: &egui::Context, only_mods: Option<Vec<String>>) {
        let Some(fnvtool) = super::compat::find_fnvtool(self.exe.as_deref()) else {
            self.message = Some(("Sibling `fnvtool` binary was not found beside the launcher or game.".into(), true));
            return;
        };
        let Some(schema_fnv) = super::compat::find_fnv_schema(&fnvtool, self.exe.as_deref()) else {
            self.message = Some(("`schemas/fnv` folder was not found beside `fnvtool`.".into(), true));
            return;
        };
        let Some(data_dir) = self.game().map(|g| g.data) else {
            self.message = Some(("Choose the game folder before running Check scripts.".into(), true));
            return;
        };

        let merge_into_existing = only_mods.is_some();
        let only_plugins: Option<HashSet<String>> = only_mods.map(|names| {
            let mut set = HashSet::new();
            for name in names {
                if let Some(plugs) = self.row_plugins.get(&name) {
                    for p in plugs {
                        set.insert(p.to_ascii_lowercase());
                    }
                }
            }
            set
        });
        if only_plugins.as_ref().is_some_and(HashSet::is_empty) {
            self.message = Some(("The selected mod(s) have no plugins to check.".into(), false));
            return;
        }

        let mods_dir = self.home.as_ref().map(|h| h.mods());
        let rows_snapshot = self.mod_rows.clone();
        let data_snapshot = self.data_plugins.clone();
        let active_order: Vec<String> = self
            .mods
            .as_ref()
            .map(|l| l.entries.iter().filter(|e| e.active).map(|e| e.name.to_ascii_lowercase()).collect())
            .unwrap_or_default();
        if let Some(only) = &only_plugins {
            if !active_order.is_empty() && only.iter().all(|p| !active_order.iter().any(|a| a == p)) {
                self.message = Some(("The selected mod(s) have no active plugins to check.".into(), false));
                return;
            }
        }

        self.jobs.cancel_script_scan();
        let started_fingerprint = self.script_scan_fingerprint();
        let progress = Arc::new(scan::ScanProgress::default());
        progress.set_phase("Preparing script check…");
        let prog_bg = Arc::clone(&progress);
        let (tx, rx) = channel();

        std::thread::spawn(move || {
            let sources = master_sources(mods_dir.as_deref(), &rows_snapshot, &data_snapshot);
            let plugin_paths: Vec<PathBuf> = if active_order.is_empty() {
                let mut names: Vec<String> = sources
                    .values()
                    .filter_map(|p| p.file_name().and_then(|n| n.to_str()).map(str::to_string))
                    .collect();
                plugins::sort_plugins(&mut names);
                names.iter().filter_map(|n| sources.get(&n.to_ascii_lowercase()).cloned()).collect()
            } else {
                active_order.iter().filter_map(|k| sources.get(k).cloned()).collect()
            };
            let outcome = super::compat::run_script_scan(
                &fnvtool,
                &schema_fnv,
                &data_dir,
                &plugin_paths,
                only_plugins.as_ref(),
                &prog_bg.cancel,
                Some(&prog_bg),
            );
            let _ = tx.send(outcome);
        });

        self.jobs.script_scan = Some(ScriptScanJob {
            rx,
            progress,
            started: std::time::Instant::now(),
            started_fingerprint,
            merge_into_existing,
        });
        ctx.request_repaint_after(Duration::from_millis(50));
    }

    pub(in crate::app) fn poll_script_scan(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.jobs.script_scan else { return };
        match job.rx.try_recv() {
            Ok(Ok(outcome)) => {
                let fp = job.started_fingerprint;
                let merge = job.merge_into_existing;
                self.jobs.script_scan = None;
                if outcome.cancelled {
                    self.message = Some(("Script check cancelled.".into(), false));
                    return;
                }
                if fp != self.script_scan_fingerprint() {
                    self.message = Some(("Script check discarded: mod list or load order changed while running.".into(), false));
                    return;
                }
                let count = outcome.results.len();
                if merge && self.script_scan_fp == Some(fp) {
                    self.script_scan_results.extend(outcome.results);
                } else {
                    self.script_scan_results = outcome.results;
                    self.script_scan_fp = Some(fp);
                }
                self.recompute_compat();
                self.message = Some((format!("Script check complete: {count} plugin(s) checked."), false));
            }
            Ok(Err(err)) => {
                self.jobs.script_scan = None;
                self.message = Some((err, true));
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.jobs.script_scan = None;
                self.message = Some(("Script check stopped unexpectedly.".into(), true));
            }
        }
    }

    /// What the plugin files of the check come from: the folder scan and the mod folders'
    /// order and on/off.
    pub(in crate::app) fn master_files_fingerprint(&self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.notes_gen.hash(&mut h);
        for r in &self.mod_rows {
            r.name.hash(&mut h);
            (r.on, r.separator).hash(&mut h);
        }
        h.finish()
    }

    /// What the checks are made from: the plugin files' fingerprint, then the load order and
    /// each plugin's on/off.
    pub(in crate::app) fn master_fingerprint(&self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.master_files_fingerprint().hash(&mut h);
        for e in self.mods.iter().flat_map(|l| l.entries.iter()) {
            e.name.to_ascii_lowercase().hash(&mut h);
            e.active.hash(&mut h);
        }
        h.finish()
    }

    /// Makes the master checks again when the order, an on/off or the folders changed.
    /// The master check for a start made before the Mods page was opened this run (its rows
    /// and folder scan are still empty): the same check over the mod list, the load order and
    /// the folders as they are on disk. Reads files and writes nothing.
    pub(in crate::app) fn master_checks_from_disk(&mut self) {
        let Some(home) = self.home.clone() else { return };
        let rows = load_mod_rows(&home);
        let data = self.game().map(|g| data_plugin_files(&g.data)).unwrap_or_default();
        let mods = home.mods();
        let files = master_sources(Some(&mods), &rows, &data);
        let mut headers = HashMap::with_capacity(files.len());
        let mut masters = HashMap::with_capacity(files.len());
        for (key, path) in &files {
            let hdr = plugins::read_plugin_header(path);
            masters.insert(key.clone(), hdr.masters.clone());
            headers.insert(key.clone(), hdr);
        }
        self.plugin_headers = headers;
        if self.mods.is_none() {
            let text = std::fs::read_to_string(home.plugins_file()).unwrap_or_default();
            self.mods = Some(plugins::PluginList::parse(&text));
        }
        let order: Vec<(String, bool)> = self.mods.iter().flat_map(|l| l.entries.iter()).map(|e| (e.name.clone(), e.active)).collect();
        let present: HashSet<String> = files.into_keys().collect();
        self.master_checks = crate::modlist::check_masters(&order, &present, &masters);
        // The Mods page works the check out again from its own scan once it is opened.
        self.master_key = None;
    }

    pub(in crate::app) fn ensure_master_checks(&mut self) {
        let key = self.master_fingerprint();
        if self.master_key == Some(key) {
            return;
        }
        self.master_key = Some(key);
        // The files a master can come from are the ones the game opens: the mod folders that
        // are on, highest first, then one left loose at the top of the mods folder, then Data.
        // The game's own lookup gives them (`plugins::layered_plugin_files`), from this page's
        // rows, which Play saves before it starts the game.
        // Walked again only when the folders or the scan changed, not for a plugin moved.
        let files_key = self.master_files_fingerprint();
        if self.master_files_key != Some(files_key) {
            self.master_files_key = Some(files_key);
            let mods = self.home.as_ref().map(|h| h.mods());
            let files = master_sources(mods.as_deref(), &self.mod_rows, &self.data_plugins);
            self.plugin_files = files.keys().cloned().collect();
            let mut headers = HashMap::with_capacity(files.len());
            let mut masters = HashMap::with_capacity(files.len());
            for (key, path) in files {
                let hdr = self
                    .header_cache
                    .entry(path.clone())
                    .or_insert_with(|| plugins::read_plugin_header(&path))
                    .clone();
                self.master_cache.insert(path, hdr.masters.clone());
                masters.insert(key.clone(), hdr.masters.clone());
                headers.insert(key, hdr);
            }
            self.plugin_headers = headers;
            self.plugin_masters = masters;
        }
        let order: Vec<(String, bool)> = self.mods.iter().flat_map(|l| l.entries.iter()).map(|e| (e.name.clone(), e.active)).collect();
        self.master_checks = crate::modlist::check_masters(&order, &self.plugin_files, &self.plugin_masters);
    }

    /// Where the game reads plugin `key` (lower case) from. `in_data`: the game's `Data` has it.
    pub(in crate::app) fn plugin_origin(&self, key: &str, in_data: bool) -> Option<Origin> {
        origin_of(key, &self.origins, in_data)
    }

    /// Open the folder an origin names with the system's file browser. Writes nothing.
    pub(in crate::app) fn open_origin(&mut self, origin: &Origin) {
        let dir = match origin {
            Origin::Mod(name) | Origin::Off(name) => Self::one_name(name).ok().and_then(|_| self.home.as_ref().map(|h| h.mods().join(name))),
            Origin::Overwrite => self.home.as_ref().map(EngineHome::overwrite),
            Origin::ModsFolder => self.home.as_ref().map(|h| h.mods()),
            Origin::Data => self.game().map(|g| g.data),
        };
        match dir {
            Some(dir) if dir.is_dir() => launch::open_folder(&dir),
            _ => self.message = Some(("That folder was not opened.".into(), true)),
        }
    }


    pub(in crate::app) fn plugin_column(&mut self, ui: &mut egui::Ui) {
        self.backup_row(ui);
        if !self.jobs.is_scanning() {
            self.ensure_master_checks();
        }
        let folders = self.plugin_folders.clone();
        let checks = self.master_checks.clone();
        let left_out = crate::modlist::plugins_left_out(&checks);
        let active = self.mods.as_ref().map(|l| l.entries.iter().filter(|e| e.active).count()).unwrap_or(0);
        // The number is how many plugins are on. There is no slot cap.
        ui.horizontal(|ui| {
            ui.label(RichText::new("Load order").small().color(theme::p().accent_text)).on_hover_text("Right-click a plugin. An ESM is a master and should sit above the plugins that need it.");
            ui.label(RichText::new(active.to_string()).small().color(theme::p().weak)).on_hover_text("Plugins that are enabled.");
            if left_out > 0 {
                warn_mark(ui, theme::p().bad);
                ui.label(RichText::new(format!("{left_out} left out for their masters")).small().color(theme::p().bad))
                    .on_hover_text("Enabled plugins whose masters are missing, off or loaded after them. The game starts without them. Hover a marked plugin for why.");
            }
        });
        let mut only_folder = self.plugin_only_folder.clone();
        if let Some(folder) = only_folder.clone() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Plugins in {folder}")).small().color(theme::p().weak));
                if ui.add(theme::button(theme::Kind::Regular, "Show every plugin")).clicked() {
                    only_folder = None;
                    self.plugin_only_folder = None;
                }
            });
        }
        let in_data: HashSet<String> = {
            let names: Vec<String> = self.mods.as_ref().map(|l| l.entries.iter().map(|e| e.name.clone()).collect()).unwrap_or_default();
            self.game().map(|g| names.into_iter().filter(|name| g.data_file(name).is_some()).map(|name| name.to_ascii_lowercase()).collect()).unwrap_or_default()
        };
        // Each entry's origin, in load order; the view order, which a sort changes and nothing else.
        let origins_now: Vec<Option<Origin>> = self
            .mods
            .as_ref()
            .map(|l| {
                l.entries
                    .iter()
                    .map(|e| {
                        let key = e.name.to_ascii_lowercase();
                        let here = in_data.contains(&key);
                        self.plugin_origin(&key, here)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let sorted = self.plugin_sort != PluginSort::Load;
        let view = plugin_view_order(&origins_now, self.plugin_sort);
        let origin_w = (ui.available_width() * 0.28).clamp(64.0, 200.0);
        let mut open_at: Option<Origin> = None;
        let mut jump_to_plugin: Option<String> = None;
        let order_snapshot: Vec<plugins::PluginEntry> = self.mods.as_ref().map(|l| l.entries.clone()).unwrap_or_default();
        let active_sel: HashSet<String> = if !self.plugin_selected.is_empty() {
            self.plugin_selected.clone()
        } else {
            self.picked_plugin.iter().cloned().collect()
        };
        let (masters_of_sel, deps_of_sel) = plugin_dependency_highlights(&active_sel, &order_snapshot, &self.plugin_masters);
        let active_detail_key: Option<String> = self
            .picked_plugin
            .clone()
            .filter(|k| order_snapshot.iter().any(|e| e.name.eq_ignore_ascii_case(k)))
            .or_else(|| (self.plugin_selected.len() == 1).then(|| self.plugin_selected.iter().next().cloned()).flatten());
        let Some(list) = &mut self.mods else {
            ui.label("No plugin list yet: set the game folder first, or start the game once.");
            return;
        };
        ui.add(theme::text_line(&mut self.plugin_find).hint_text("Find a plugin").desired_width(ui.available_width()));
        // The column headings, inset as the rows are. Origin sorts: A to Z, Z to A, load order.
        Frame::new().inner_margin(Margin::symmetric(10, 0)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Plugin").small().color(theme::p().weak));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.allocate_ui_with_layout(Vec2::new(origin_w, 18.0), Layout::left_to_right(Align::Center), |ui| {
                        ui.set_width(origin_w);
                        let text = match self.plugin_sort {
                            PluginSort::Load => "Origin",
                            PluginSort::OriginUp => "Origin A–Z",
                            PluginSort::OriginDown => "Origin Z–A",
                        };
                        let color = if sorted { theme::p().gold } else { theme::p().weak };
                        let head = ui
                            .add(egui::Label::new(RichText::new(text).small().color(color)).sense(Sense::click()))
                            .on_hover_text("Where the game reads each plugin from. Click to sort by it, again to reverse, and a third time for the load order. Sorting changes only the view, and a sorted list cannot be dragged.")
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        if head.clicked() {
                            self.plugin_sort = self.plugin_sort.next();
                        }
                    });
                });
            });
        });
        let find = self.plugin_find.trim().to_ascii_lowercase();
        let present = self.mods_present.clone();
        let is_esm: Vec<bool> = list.entries.iter().map(|e| e.name.to_ascii_lowercase().ends_with(".esm")).collect();
        // Not loading: a master problem, no file the game can open (checked once the files are
        // known), or a header that cannot be read [hypothesis: the engine fails to open it too].
        let files_known = self.master_files_key.is_some();
        let left_out: Vec<bool> = list
            .entries
            .iter()
            .map(|e| {
                let key = e.name.to_ascii_lowercase();
                matches!(self.master_checks.get(&key), Some(crate::modlist::MasterCheck::Problems(_)))
                    || (files_known && !self.plugin_files.contains(&key))
                    || matches!(self.plugin_masters.get(&key), Some(plugins::Masters::Unreadable))
            })
            .collect();
        let active: Vec<bool> = list.entries.iter().map(|e| e.active).collect();
        let load_index = crate::modlist::load_indices(&active, &left_out);
        let n = list.entries.len();
        let is_base: Vec<bool> = list.entries.iter().map(|e| e.name.eq_ignore_ascii_case("FalloutNV.esm")).collect();
        let fixed = is_base.iter().take_while(|b| **b).count();
        let mut moved: Option<(usize, usize)> = None;
        let mut toggled = false;
        let mut menu: Option<PluginAct> = None;
        let details_h = if active_detail_key.is_some() {
            if self.plugin_details_open { 136.0 } else { 28.0 }
        } else {
            0.0
        };
        let list_max_h = (ui.available_height() - details_h).max(110.0);
        egui::ScrollArea::both()
            .id_salt("plugin-rows")
            .max_height(list_max_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
            let mut rects = Vec::with_capacity(n);
            let mut last_esm = false;
            for &i in &view {
                let e = &mut list.entries[i];
                if !find.is_empty() && !e.name.to_ascii_lowercase().contains(&find) {
                    continue;
                }
                if let Some(only) = &only_folder {
                    let key = e.name.to_ascii_lowercase();
                    let in_folder = self.folder_files.get(only).is_some_and(|files| {
                        files.iter().any(|f| f.rsplit(['/', '\\']).next().unwrap_or(f).eq_ignore_ascii_case(&key))
                    });
                    if !in_folder {
                        continue;
                    }
                }
                if !sorted && last_esm && !is_esm[i] {
                    ui.separator();
                }
                last_esm = is_esm[i];
                let base = is_base[i];
                let row_key = e.name.to_ascii_lowercase();
                let dragged = self.mods_drag == Some(i);
                let picked = self.plugin_selected.contains(&row_key);
                let is_master_hl = !picked && masters_of_sel.contains(&row_key);
                let is_dep_hl = !picked && deps_of_sel.contains(&row_key);
                let (fill, stroke) = if dragged || picked {
                    let f = theme::p().selected;
                    let thin = theme::box_fill(ui, f) != f;
                    let s = if dragged || thin { Stroke::new(1.0, theme::p().gold_dim) } else { Stroke::NONE };
                    (f, s)
                } else if is_master_hl {
                    (
                        theme::p().card.lerp_to_gamma(theme::p().winner, 0.18),
                        Stroke::new(1.0, theme::p().winner.gamma_multiply(0.75)),
                    )
                } else if is_dep_hl {
                    (
                        theme::p().card.lerp_to_gamma(theme::p().loser, 0.18),
                        Stroke::new(1.0, theme::p().loser.gamma_multiply(0.75)),
                    )
                } else {
                    (theme::p().card, Stroke::NONE)
                };
                let sense = if base { Sense::click() } else { Sense::click_and_drag() };
                let mut name_rect = egui::Rect::NOTHING;
                let row = ui.scope_builder(egui::UiBuilder::new().id_salt(("mod-row", i)).sense(sense), |ui| {
                    let hot = !base && (dragged || ui.response().hovered());
                    Frame::new().fill(theme::box_fill(ui, fill)).stroke(stroke).corner_radius(theme::p().radius(4)).inner_margin(Margin::symmetric(10, 4)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (grip, _) = ui.allocate_exact_size(Vec2::new(14.0, 18.0), Sense::hover());
                            // No grip while sorted: that list cannot be dragged. The space stays, so the columns line up.
                            if !base && !sorted {
                                let c = if hot { theme::p().gold } else { theme::p().weak };
                                for k in [-4.0, 0.0, 4.0] {
                                    let y = grip.center().y + k;
                                    ui.painter().line_segment([egui::pos2(grip.left() + 1.0, y), egui::pos2(grip.right() - 1.0, y)], Stroke::new(1.5, c));
                                }
                            }
                            let place = if sorted { "Load position. A higher number loads later." } else { "Priority. A plugin lower in this list loads later." };
                            ui.label(RichText::new(format!("{i:02}")).small().monospace().color(theme::p().weak)).on_hover_text(place);
                            match load_index.get(i).copied().flatten() {
                                Some(index) => ui.label(RichText::new(format!("{index:02X}")).monospace().color(theme::p().weak)).on_hover_text("Mod index: the plugin's place among the plugins that load, the first two digits of its form IDs in a save."),
                                None => ui.label(RichText::new("—").monospace().color(theme::p().weak)).on_hover_text("No mod index: this plugin does not load (it is off, its file is not found or cannot be read, it is left out for its masters, or it is past the 255th)."),
                            };
                            if ui.add_enabled(!base, egui::Checkbox::without_text(&mut e.active)).changed() {
                                self.mods_dirty = true;
                                toggled = true;
                                self.picked_plugin = Some(row_key.clone());
                                jump_to_plugin = Some(row_key.clone());
                            }
                            let origin = origins_now[i].as_ref();
                            let hdr = self.plugin_headers.get(&row_key);
                            let check_for_row = checks.get(&row_key);
                            name_rect = {
                                let grey = !base && !origin.is_some_and(Origin::read);
                                let text = if grey { RichText::new(&e.name).color(theme::p().weak) } else { RichText::new(&e.name) };
                                let rest = (ui.available_width() - origin_w - ui.spacing().item_spacing.x).max(48.0);
                                let show_tooltip = |ui: &mut egui::Ui| {
                                    ui.set_max_width(360.0);
                                    let kind = plugin_kind_label(&e.name, hdr);
                                    ui.label(RichText::new(format!("{}  ·  {kind}", e.name)).strong());
                                    let mut meta_parts = Vec::new();
                                    meta_parts.push(format!("Origin: {}", origin.map_or_else(|| "—".to_string(), Origin::label)));
                                    if let Some(sz) = hdr.and_then(|h| h.file_size) {
                                        meta_parts.push(super::byte_size(sz));
                                    }
                                    if let Some(rc) = hdr.and_then(|h| h.record_count) {
                                        meta_parts.push(format!("{rc} records"));
                                    }
                                    ui.label(RichText::new(meta_parts.join(" · ")).small().color(theme::p().weak));
                                    if grey {
                                        ui.label(RichText::new("Not in a mod that is on, the mods folder, or Data.").small().color(theme::p().bad));
                                    }
                                    if let Some(h) = hdr {
                                        if !h.author.is_empty() {
                                            ui.label(RichText::new(format!("Author: {}", h.author)).small().color(theme::p().weak));
                                        }
                                        if !h.description.is_empty() {
                                            let desc = if h.description.chars().count() > 240 {
                                                let mut d: String = h.description.chars().take(240).collect();
                                                d.push('…');
                                                d
                                            } else {
                                                h.description.clone()
                                            };
                                            ui.label(RichText::new(desc).small().color(theme::p().weak));
                                        }
                                    }
                                    if let Some(plugins::Masters::Listed(masts)) = self.plugin_masters.get(&row_key) {
                                        if !masts.is_empty() {
                                            ui.add_space(3.0);
                                            ui.label(RichText::new(format!("Masters ({}):", masts.len())).small().strong());
                                            let bad_set: HashSet<String> = match check_for_row {
                                                Some(crate::modlist::MasterCheck::Problems(ps)) => {
                                                    ps.iter().map(|p| p.master().to_ascii_lowercase()).collect()
                                                }
                                                _ => HashSet::new(),
                                            };
                                            for m in masts.iter().take(8) {
                                                let col = if bad_set.contains(&m.to_ascii_lowercase()) {
                                                    theme::p().bad
                                                } else {
                                                    theme::p().weak
                                                };
                                                ui.label(RichText::new(format!("  • {m}")).small().color(col));
                                            }
                                            if masts.len() > 8 {
                                                ui.label(RichText::new(format!("  +{} more", masts.len() - 8)).small().color(theme::p().weak));
                                            }
                                        }
                                    }
                                    let deps_for_tip = plugin_dependents_list(&row_key, &order_snapshot, &self.plugin_masters);
                                    if !deps_for_tip.is_empty() {
                                        ui.add_space(3.0);
                                        let preview = if deps_for_tip.len() <= 5 {
                                            deps_for_tip.join(", ")
                                        } else {
                                            format!("{}, +{} more", deps_for_tip[..5].join(", "), deps_for_tip.len() - 5)
                                        };
                                        ui.label(RichText::new(format!("Dependents ({}): {preview}", deps_for_tip.len())).small().color(theme::p().weak));
                                    }
                                };
                                ui.allocate_ui_with_layout(Vec2::new(rest, 18.0), Layout::left_to_right(Align::Center), |ui| {
                                    ui.set_width(rest);
                                    if is_master_hl || is_dep_hl {
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if is_master_hl && is_dep_hl {
                                                ui.label(RichText::new("master · dep").small().color(theme::p().winner));
                                            } else if is_master_hl {
                                                ui.label(RichText::new("master").small().color(theme::p().winner));
                                            } else {
                                                ui.label(RichText::new("dependent").small().color(theme::p().loser));
                                            }
                                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                                let lab = ui.add(egui::Label::new(text).truncate());
                                                let rect = lab.rect;
                                                lab.on_hover_ui(show_tooltip);
                                                rect
                                            })
                                            .inner
                                        })
                                        .inner
                                    } else {
                                        let lab = ui.add(egui::Label::new(text).wrap());
                                        let rect = lab.rect;
                                        lab.on_hover_ui(show_tooltip);
                                        rect
                                    }
                                }).inner
                            };
                            ui.allocate_ui_with_layout(Vec2::new(origin_w, 18.0), Layout::left_to_right(Align::Center), |ui| {
                                ui.set_width(origin_w);
                                let text = origin.map_or_else(|| "—".to_string(), Origin::label);
                                let shown = if origin.is_some_and(Origin::read) { RichText::new(text).small() } else { RichText::new(text).small().color(theme::p().weak) };
                                ui.add(egui::Label::new(shown).truncate()).on_hover_text(origin_tip(origin));
                            });
                            let key = e.name.to_ascii_lowercase();
                            if !present.is_empty() && !present.contains(&key) {
                                ui.label(RichText::new("missing").small().color(theme::p().bad));
                            }
                            if self.overwrite_plugins.contains_key(&key) {
                                if let Some(have) = folders.get(&key).filter(|v| !v.is_empty()) {
                                    let lost: Vec<&str> = have.iter().map(String::as_str).collect();
                                    let skipped = if lost.len() == 1 {
                                        format!("The copy in {} is skipped.", lost[0])
                                    } else {
                                        format!("The copies in these mods are skipped: {}.", lost.join(", "))
                                    };
                                    ui.label(RichText::new("The copy in Overwrite is used.").small().color(theme::p().good));
                                    ui.label(RichText::new(skipped).small().color(theme::p().bad)).on_hover_text(lost.iter().map(|loser| note_files(&self.folder_files, loser, &e.name)).collect::<Vec<_>>().join("\n"));
                                }
                            } else if let Some(have) = folders.get(&key).filter(|v| v.len() > 1) {
                                if let Some(win) = have.last() {
                                    let lost: Vec<&str> = have[..have.len() - 1].iter().map(String::as_str).collect();
                                    let skipped = if lost.len() == 1 {
                                        format!("The copy in {} is skipped.", lost[0])
                                    } else {
                                        format!("The copies in these mods are skipped: {}.", lost.join(", "))
                                    };
                                    ui.label(RichText::new(format!("The copy in {win} is used.")).small().color(theme::p().good)).on_hover_text(note_files(&self.folder_files, win, &e.name));
                                    ui.label(RichText::new(skipped).small().color(theme::p().bad)).on_hover_text(lost.iter().map(|loser| note_files(&self.folder_files, loser, &e.name)).collect::<Vec<_>>().join("\n"));
                                }
                            }
                            if e.active {
                                match checks.get(&key) {
                                    Some(crate::modlist::MasterCheck::Problems(problems)) => {
                                        let names: Vec<&str> = problems.iter().map(|p| p.master()).collect();
                                        let lines: Vec<String> = problems.iter().map(|p| format!("• {}", p.line())).collect();
                                        let tip = format!("The game leaves this plugin out, and any plugin that needs it:\n{}", lines.join("\n"));
                                        warn_mark(ui, theme::p().bad).on_hover_text(&tip);
                                        ui.label(RichText::new(format!("needs {}", names.join(", "))).small().color(theme::p().bad)).on_hover_text(tip);
                                    }
                                    Some(crate::modlist::MasterCheck::CantCheck(why)) => {
                                        ui.label(RichText::new("masters not checked").small().color(theme::p().weak)).on_hover_text(*why);
                                    }
                                    None => {}
                                }
                            }
                        });
                    });
                });
                let resp = row.response;
                let plugin_name = e.name.clone();
                let plugin_on = e.active;
                let has_origin = origins_now[i].is_some();
                resp.container_context_menu(|ui| {
                    Self::plugin_row_menu(ui, &plugin_name, plugin_on, base, i, has_origin, &mut menu);
                });
                if resp.secondary_clicked() && !base {
                    let key = plugin_name.to_ascii_lowercase();
                    if !self.plugin_selected.contains(&key) {
                        self.plugin_selected.clear();
                        self.plugin_selected.insert(key);
                    }
                }
                if base && resp.clicked() {
                    let key = e.name.to_ascii_lowercase();
                    self.plugin_selected.clear();
                    self.plugin_selected.insert(key.clone());
                    self.picked_plugin = Some(key);
                }
                if !base {
                    if !sorted && resp.drag_started_by(egui::PointerButton::Primary) {
                        self.mods_drag = Some(i);
                    }
                    if resp.clicked() {
                        let key = e.name.to_ascii_lowercase();
                        let ctrl = ui.input(|i| i.modifiers.ctrl || i.modifiers.command);
                        if ctrl {
                            if !self.plugin_selected.insert(key.clone()) {
                                self.plugin_selected.remove(&key);
                            }
                        } else if !resp.interact_pointer_pos().is_some_and(|p| name_rect.contains(p)) {
                            self.plugin_selected.clear();
                            self.plugin_selected.insert(key.clone());
                            self.picked_plugin = Some(key.clone());
                            jump_to_plugin = Some(key);
                        }
                    }
                    if resp.clicked() && resp.interact_pointer_pos().is_some_and(|p| name_rect.contains(p)) {
                        e.active = !e.active;
                        self.mods_dirty = true;
                        toggled = true;
                    }
                    if !sorted {
                        let _ = resp.clone().on_hover_cursor(egui::CursorIcon::Grab);
                    }
                }
                rects.push(resp.rect);
            }
            if let Some(act) = menu.take() {
                match act {
                    PluginAct::Show(index) => {
                        if let Some(name) = list.entries.get(index).map(|e| e.name.to_ascii_lowercase()) {
                            self.picked_plugin = Some(name.clone());
                            jump_to_plugin = Some(name);
                        }
                        open_at = origins_now.get(index).cloned().flatten();
                    }
                    PluginAct::Copy(name) => self.message = Some((format!("Copied {name}."), false)),
                    PluginAct::Selected(on) => {
                        let names = self.plugin_selected.clone();
                        for entry in &mut list.entries {
                            if names.contains(&entry.name.to_ascii_lowercase()) && !entry.name.eq_ignore_ascii_case("FalloutNV.esm") && entry.active != on {
                                entry.active = on;
                                self.mods_dirty = true;
                                toggled = true;
                            }
                        }
                    }
                    PluginAct::All(on) => {
                        for entry in &mut list.entries {
                            if !entry.name.eq_ignore_ascii_case("FalloutNV.esm") && entry.active != on {
                                entry.active = on;
                                self.mods_dirty = true;
                                toggled = true;
                            }
                        }
                    }
                }
            }
            if toggled {
                let homes = self.plugin_home.clone();
                let active_now: HashSet<String> = list.entries.iter().filter(|e| e.active).map(|e| e.name.to_ascii_lowercase()).collect();
                for row in &mut self.mod_rows {
                    let has = homes.values().any(|folder| folder == &row.name);
                    if !has {
                        continue;
                    }
                    row.on = homes.iter().any(|(plugin, folder)| folder == &row.name && active_now.contains(plugin));
                }
            }
            if !find.is_empty() || only_folder.is_some() || sorted {
                return;
            }
            let Some(from) = self.mods_drag else { return };
            let ctx = ui.ctx().clone();
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            let Some(pos) = ctx.pointer_latest_pos() else { return };
            let centers: Vec<f32> = rects.iter().map(|r| r.center().y).collect();
            let gap = insertion_index(&centers, pos.y).max(fixed);
            if let (Some(first), Some(last)) = (rects.first(), rects.last()) {
                let y = if gap < rects.len() { rects[gap].top() - ui.spacing().item_spacing.y / 2.0 } else { last.bottom() + ui.spacing().item_spacing.y / 2.0 };
                ui.painter().line_segment([egui::pos2(first.left(), y), egui::pos2(first.right(), y)], Stroke::new(2.0, theme::p().gold));
            }
            let clip = ui.clip_rect();
            let edge = 36.0;
            if pos.y < clip.top() + edge {
                ui.scroll_with_delta(Vec2::new(0.0, 8.0));
            } else if pos.y > clip.bottom() - edge {
                ui.scroll_with_delta(Vec2::new(0.0, -8.0));
            }
            ctx.request_repaint();
            if !ctx.input(|i| i.pointer.any_down()) {
                self.mods_drag = None;
                let to = move_target(from, gap);
                if to != from {
                    moved = Some((from, to));
                }
            }
        });
        let did_move = moved.is_some();
        if let Some((from, to)) = moved {
            let e = list.entries.remove(from);
            list.entries.insert(to, e);
            self.mods_dirty = true;
        }
        if toggled || did_move {
            self.bump_mod_mutation();
            self.recompute_clashes();
            self.recompute_compat();
            self.invalidate_stale_script_scan();
        }
        if let Some(origin) = open_at {
            self.open_origin(&origin);
        }
        if let Some(key) = jump_to_plugin {
            let in_data = self.game().is_some_and(|g| g.data_file(&key).is_some());
            if let Some(Origin::Mod(m) | Origin::Off(m)) = self.plugin_origin(&key, in_data) {
                self.jump_to_mod(&m);
            }
        }
        if let Some(detail_key) = active_detail_key {
            self.render_plugin_details_pane(ui, &detail_key, &order_snapshot, &origins_now, &load_index, &checks);
        }
    }

    fn render_plugin_details_pane(
        &mut self,
        ui: &mut egui::Ui,
        detail_key: &str,
        order: &[plugins::PluginEntry],
        origins: &[Option<Origin>],
        load_index: &[Option<u8>],
        checks: &HashMap<String, crate::modlist::MasterCheck>,
    ) {
        let Some(pos) = order.iter().position(|e| e.name.eq_ignore_ascii_case(detail_key)) else {
            return;
        };
        let display_name = order[pos].name.clone();
        let origin = origins.get(pos).and_then(Option::as_ref);
        let idx_text = load_index
            .get(pos)
            .copied()
            .flatten()
            .map_or_else(|| "—".to_string(), |idx| format!("{idx:02X}"));
        let hdr = self.plugin_headers.get(detail_key);
        let kind = plugin_kind_label(&display_name, hdr);
        let check = checks.get(detail_key);
        let deps = plugin_dependents_list(detail_key, order, &self.plugin_masters);
        let mut select_plugin: Option<String> = None;
        let mut jump_mod: Option<String> = None;

        Frame::new()
            .fill(theme::box_fill(ui, theme::p().card))
            .stroke(Stroke::new(1.0, theme::p().line))
            .corner_radius(theme::p().radius(4))
            .inner_margin(Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.horizontal(|ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("Plugin details — {display_name}"))
                                .small()
                                .strong()
                                .color(theme::p().accent_text),
                        )
                        .truncate(),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let toggle_label = if self.plugin_details_open { "Hide" } else { "Show" };
                        if ui.add(theme::button(theme::Kind::Regular, toggle_label).small()).clicked() {
                            self.plugin_details_open = !self.plugin_details_open;
                        }
                        if let Some(Origin::Mod(m) | Origin::Off(m)) = origin {
                            if ui.add(theme::button(theme::Kind::Regular, "Jump to mod").small()).clicked() {
                                jump_mod = Some(m.clone());
                            }
                        }
                    });
                });
                if !self.plugin_details_open {
                    return;
                }
                egui::ScrollArea::vertical()
                    .id_salt("plugin-details-scroll")
                    .max_height((ui.available_height() - 2.0).max(40.0))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.spacing_mut().interact_size.y = 14.0;
                        let mut summary_parts = vec![kind.to_string(), format!("Index {idx_text}")];
                        let mut tip_parts = vec![kind.to_string(), format!("Index: {idx_text}")];
                        if let Some(sz) = hdr.and_then(|h| h.file_size) {
                            let s = super::byte_size(sz);
                            summary_parts.push(s.clone());
                            tip_parts.push(s);
                        }
                        if let Some(rc) = hdr.and_then(|h| h.record_count) {
                            summary_parts.push(format!("{rc} rec"));
                            tip_parts.push(format!("{rc} records"));
                        }
                        if let Some(hv) = hdr.and_then(|h| h.header_version) {
                            tip_parts.push(format!("HEDR {hv:.2}"));
                        }
                        let origin_label = origin.map_or_else(|| "—".to_string(), Origin::label);
                        tip_parts.push(format!("Origin: {origin_label}"));
                        if let Some(h) = hdr {
                            if !h.author.is_empty() {
                                summary_parts.push(format!("by {}", h.author));
                                tip_parts.push(format!("Author: {}", h.author));
                            }
                        }
                        let summary_line = summary_parts.join(" · ");
                        let summary_tip = tip_parts.join(" · ");
                        ui.add(
                            egui::Label::new(RichText::new(summary_line).small().color(theme::p().weak))
                                .truncate(),
                        )
                        .on_hover_text(summary_tip);

                        if let Some(h) = hdr {
                            if !h.description.is_empty() {
                                ui.add(
                                    egui::Label::new(RichText::new(&h.description).small().color(theme::p().weak))
                                        .truncate(),
                                )
                                .on_hover_text(&h.description);
                            }
                        }

                        // Masters list with click-to-select and inline problem reasons.
                        match self.plugin_masters.get(detail_key) {
                            Some(plugins::Masters::Listed(masts)) => {
                                let problem_map: HashMap<String, String> = match check {
                                    Some(crate::modlist::MasterCheck::Problems(ps)) => {
                                        ps.iter().map(|p| (p.master().to_ascii_lowercase(), p.line())).collect()
                                    }
                                    _ => HashMap::new(),
                                };
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    ui.label(RichText::new(format!("Masters ({}):", masts.len())).small().strong());
                                    for m in masts {
                                        let mk = m.to_ascii_lowercase();
                                        let prob = problem_map.get(&mk);
                                        let color = if prob.is_some() { theme::p().bad } else { theme::p().winner };
                                        let mut resp = ui
                                            .add(egui::Label::new(RichText::new(m).small().color(color)).sense(Sense::click()))
                                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                                        if let Some(reason) = prob {
                                            resp = resp.on_hover_text(reason);
                                        }
                                        if resp.clicked() {
                                            select_plugin = Some(mk);
                                        }
                                    }
                                });
                            }
                            Some(plugins::Masters::Compressed) => {
                                ui.label(RichText::new("Masters: header is compressed").small().color(theme::p().weak));
                            }
                            Some(plugins::Masters::Unreadable) | None => {
                                ui.label(RichText::new("Masters: header unreadable").small().color(theme::p().bad));
                            }
                        }

                        // Dependents list with click-to-select.
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(RichText::new(format!("Dependents ({}):", deps.len())).small().strong());
                            for dep in &deps {
                                let dk = dep.to_ascii_lowercase();
                                let resp = ui
                                    .add(egui::Label::new(RichText::new(dep).small().color(theme::p().loser)).sense(Sense::click()))
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                if resp.clicked() {
                                    select_plugin = Some(dk);
                                }
                            }
                        });

                        // Matching BSA/BA2 archives in the owning mod folder (prefix match on plugin stem).
                        if let Some(Origin::Mod(mod_name) | Origin::Off(mod_name)) = origin {
                            let stem = display_name
                                .rsplit_once('.')
                                .map_or(display_name.as_str(), |(s, _)| s)
                                .to_ascii_lowercase();
                            if let Some(files) = self.folder_files.get(mod_name) {
                                let matching: Vec<String> = crate::modlist::bsa_names(files)
                                    .into_iter()
                                    .filter(|b| b.to_ascii_lowercase().starts_with(&stem))
                                    .collect();
                                if !matching.is_empty() {
                                    let arch_text = format!("Archives: {}", matching.join(", "));
                                    ui.add(egui::Label::new(RichText::new(&arch_text).small().color(theme::p().weak)).truncate())
                                        .on_hover_text(arch_text);
                                }
                            }
                        }
                    });
            });

        if let Some(key) = select_plugin {
            self.plugin_selected.clear();
            self.plugin_selected.insert(key.clone());
            self.picked_plugin = Some(key);
        }
        if let Some(m) = jump_mod {
            self.jump_to_mod(&m);
        }
    }



    /// Asks for a path off Windows: the desktop's file dialog on a thread of its own, or `ask`
    /// itself (the path box) where there is none (macOS; `system_dialog.rs`). While a dialog is
    /// open the buttons start no second one.
    pub(in crate::app) fn ask_path(&mut self, ask: PathBox<PathFor>) {
        if self.path_dialog.is_some() {
            return;
        }
        if cfg!(target_os = "macos") {
            self.path_box = Some(ask);
            return;
        }
        // The text the box would open with is where the dialog starts, when it is a full path.
        let start = Some(PathBuf::from(ask.text.trim())).filter(|p| p.is_absolute());
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        let commands = system_dialog::dialog_commands(ask.kind, &ask.title, start.as_deref(), &desktop);
        match system_dialog::Dialog::start(commands) {
            Ok(dialog) => {
                self.path_box = None;
                self.path_dialog = Some((dialog, ask));
            }
            Err(_) => self.path_box = Some(ask),
        }
    }

    /// The file dialog's answer once it is in, and the path box while one is open: either answer
    /// runs what the picker's answer runs on Windows.
    pub(in crate::app) fn path_box_window(&mut self, ctx: &egui::Context) {
        if let Some((dialog, _)) = &self.path_dialog {
            if !dialog.is_finished() {
                // Nothing else wakes the window when the dialog closes.
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            } else if let Some((dialog, ask)) = self.path_dialog.take() {
                match dialog.answer() {
                    system_dialog::Answer::Picked(path) => self.path_answer(ask.purpose, path),
                    system_dialog::Answer::Cancelled => {}
                    system_dialog::Answer::Failed => self.path_box = Some(ask),
                }
            }
        }
        let Some(open_box) = self.path_box.as_mut() else { return };
        match open_box.show(ctx) {
            path_box::Answer::Open => {}
            path_box::Answer::Cancel => self.path_box = None,
            path_box::Answer::Path(path) => {
                let Some(done) = self.path_box.take() else { return };
                self.path_answer(done.purpose, path);
            }
        }
    }

    /// Runs what a picked path is for, with the guards against a target that changed meanwhile.
    pub(in crate::app) fn path_answer(&mut self, purpose: PathFor, path: PathBuf) {
        match purpose {
            PathFor::InstallMod => self.begin_install(path),
            PathFor::AddTool => self.add_tool(&path),
            PathFor::LocateTool(index, stored) => {
                if self.tools.get(index).is_some_and(|t| t.path.trim() == stored) {
                    self.set_tool_path(index, &path);
                }
            }
            PathFor::ToolEditPath(index) if self.tool_edit == Some(index) => {
                let game_root = self.game().map(|g| g.root);
                self.tool_edit_path = tools::stored_path(&path, game_root.as_deref());
            }
            PathFor::ToolEditPath(_) => {}
            PathFor::ToolEditWorkdir(index) if self.tool_edit == Some(index) => {
                let game_root = self.game().map(|g| g.root);
                self.tool_edit_work = tools::stored_path(&path, game_root.as_deref());
            }
            PathFor::ToolEditWorkdir(_) => {}
            PathFor::IniExe => self.ini.exe = path.display().to_string(),
            PathFor::GameFolder => self.game_edit = path.display().to_string(),
            PathFor::HomeFolder => self.home_pending = Some(home_folder::Pending { to: path, copy: true }),
            PathFor::LauncherExe => match mounted_exe_refusal(&path, self.appimage_mount.as_deref()) {
                Some(why) => self.message = Some((format!("{why}: the game program was not changed."), true)),
                None => self.set_launcher_key("Exe", &path.display().to_string()),
            },
            PathFor::ThemePicture { editor, part } => self.picture_chosen(editor, part, path),
            PathFor::ThemeFont { editor } => self.font_chosen(editor, path),
        }
    }

    /// Names a separator in the mod list. A separator is not a mod and it is not installed.
    pub(in crate::app) fn separator_window(&mut self, ctx: &egui::Context) {
        if self.separator_at.is_none() && self.separator_edit.is_none() {
            return;
        }
        let renaming = self.separator_edit.is_some();
        let mut open = true;
        egui::Window::new(if renaming { "Rename separator" } else { "Add separator" })
            .collapsible(false)
            .resizable(false)
            .constrain(true)
            .max_size(fit_to_screen(ctx))
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_min_width(320.0);
                ui.label(RichText::new("A separator. Not a mod, and it holds no plugins or loose files.").small().color(theme::p().weak));
                let edit = ui.add(theme::text_line(&mut self.separator_name).hint_text("Separator name").desired_width(300.0));
                if self.separator_focus {
                    edit.request_focus();
                    self.separator_focus = false;
                }
                ui.horizontal(|ui| {
                    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if ui.add(theme::button(theme::Kind::Regular, if renaming { "Rename" } else { "Add" })).clicked() || (enter && (edit.lost_focus() || edit.has_focus())) {
                        self.commit_separator();
                    }
                    if ui.add(theme::button(theme::Kind::Regular, "Cancel")).clicked() {
                        self.separator_at = None;
                        self.separator_edit = None;
                        self.separator_name.clear();
                    }
                });
            });
        if !open {
            self.separator_at = None;
            self.separator_edit = None;
            self.separator_name.clear();
        }
    }



    /// Plugins of a folder just added get a line. A new folder is on, so those plugins are on.
    /// Without this the folder shows in Mod Order and the plugin list does not change.
    pub(in crate::app) fn adopt_new_plugins(&mut self) {
        let Some(home) = self.home.clone() else { return };
        self.merge_found_mods(&home);
        let mods = home.mods();
        let mut found = Vec::new();
        for row in &self.mod_rows {
            if row.separator {
                continue;
            }
            for (plugin, _) in plugins::plugins_in_tree(&mods.join(&row.name)) {
                found.push((plugin, row.on));
            }
        }
        if self.mods.is_none() {
            let text = std::fs::read_to_string(home.plugins_file()).unwrap_or_default();
            self.mods = Some(plugins::PluginList::parse(&text));
        }
        if let Some(list) = &mut self.mods {
            let names: Vec<String> = found.iter().map(|(n, _)| n.clone()).collect();
            let added = list.add_new(&names);
            for (plugin, on) in &found {
                if *on && added.iter().any(|n| n.eq_ignore_ascii_case(plugin)) {
                    if let Some(e) = list.entries.iter_mut().find(|e| e.name.eq_ignore_ascii_case(plugin)) {
                        e.active = true;
                    }
                }
            }
        }
        for (plugin, _) in &found {
            self.mods_present.insert(plugin.to_ascii_lowercase());
        }
        self.refresh_plugin_notes();
        self.mods_dirty = true;
    }

    pub(in crate::app) fn finish_import(&mut self, result: Result<String, String>) {
        match result {
            Ok(name) => {
                self.page = Page::Mods;
                // Added by the launcher, so on. A mod already listed keeps its tick.
                if !self.mod_rows.iter().any(|r| !r.separator && r.name.eq_ignore_ascii_case(&name)) {
                    self.mod_rows.push(ModRow::module(name.clone(), true));
                }
                self.adopt_new_plugins();
                self.message = Some((format!("Added {name}. Its plugins are in the list. Save to keep that."), false));
            }
            Err(e) => self.message = Some((e, true)),
        }
    }





















    pub(in crate::app) fn write_mod_order(&self) -> Result<(), String> {
        let home = self.home.as_ref().ok_or("no home folder")?;
        let game = self.game();
        std::fs::create_dir_all(&home.root).map_err(|e| format!("{}: {e}", home.root.display()))?;
        for (file, body) in [("mod-order.txt", Self::modlist_text(&self.mod_rows)), (HOME_LOCKS, Self::locks_text(&self.mod_rows))] {
            let path = home.root.join(file);
            guard_write(&path, game.as_ref()).map_err(|e| e.to_string())?;
            std::fs::write(&path, body).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        Ok(())
    }


    /// Picks up new mod folders, their plugins and the profile list off the UI thread, keeping
    /// the order of what is already listed and unsaved drags.
    pub(in crate::app) fn rescan_mods(&mut self) {
        self.start_mod_scan(true);
    }

    pub(in crate::app) fn merge_found_mods(&mut self, home: &EngineHome) {
        let first = !home.root.join("mod-order.txt").is_file();
        scan::add_found_rows(&mut self.mod_rows, &crate::modlist::mod_folders(&home.mods()).unwrap_or_default(), first);
        self.refresh_plugin_notes();
    }

}

/// Outcome decision for a finished background mod-folder scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModScanDisposition {
    UserCancelled,
    Discard,
    Defer,
    Restart,
    Apply,
}

fn mod_scan_disposition(
    user_cancelled: bool,
    scanned_cancelled: bool,
    same_target: bool,
    blocked: bool,
    obsolete: bool,
) -> ModScanDisposition {
    if user_cancelled {
        ModScanDisposition::UserCancelled
    } else if !same_target {
        ModScanDisposition::Discard
    } else if blocked {
        ModScanDisposition::Defer
    } else if obsolete || scanned_cancelled {
        ModScanDisposition::Restart
    } else {
        ModScanDisposition::Apply
    }
}

/// Returns `(clear_cached_results, cancel_running_job)` when the script-scan fingerprint changes.
fn script_scan_invalidation(current_fp: u64, cached_fp: Option<u64>, running_fp: Option<u64>) -> (bool, bool) {
    let clear_cached = cached_fp.is_some_and(|prev| prev != current_fp);
    let cancel_job = clear_cached || running_fp.is_some_and(|started| started != current_fp);
    (clear_cached, cancel_job)
}

fn plugin_kind_label(name: &str, hdr: Option<&plugins::PluginHeader>) -> &'static str {
    let is_esm_ext = name.to_ascii_lowercase().ends_with(".esm");
    let master_flag = hdr.is_some_and(|h| h.is_master_flag);
    match (is_esm_ext, master_flag) {
        (true, _) => "Master (ESM)",
        (false, true) => "ESM-flagged ESP",
        (false, false) => "Plugin (ESP)",
    }
}

/// Computes `(masters_of_selected, dependents_of_selected)` lowercase plugin keys, excluding
/// plugins that are themselves selected.
pub(in crate::app) fn plugin_dependency_highlights(
    selected: &HashSet<String>,
    order: &[plugins::PluginEntry],
    masters: &HashMap<String, plugins::Masters>,
) -> (HashSet<String>, HashSet<String>) {
    let mut masters_of_selected = HashSet::new();
    let mut dependents_of_selected = HashSet::new();
    if selected.is_empty() {
        return (masters_of_selected, dependents_of_selected);
    }
    for sel in selected {
        if let Some(plugins::Masters::Listed(masts)) = masters.get(sel) {
            for m in masts {
                let mk = m.to_ascii_lowercase();
                if !selected.contains(&mk) {
                    masters_of_selected.insert(mk);
                }
            }
        }
    }
    for entry in order {
        let key = entry.name.to_ascii_lowercase();
        if selected.contains(&key) {
            continue;
        }
        if let Some(plugins::Masters::Listed(masts)) = masters.get(&key) {
            if masts.iter().any(|m| selected.contains(&m.to_ascii_lowercase())) {
                dependents_of_selected.insert(key);
            }
        }
    }
    (masters_of_selected, dependents_of_selected)
}

/// Returns display names (in load order) of all plugins that list `target_key` in their `MAST`.
pub(in crate::app) fn plugin_dependents_list(
    target_key: &str,
    order: &[plugins::PluginEntry],
    masters: &HashMap<String, plugins::Masters>,
) -> Vec<String> {
    let target = target_key.to_ascii_lowercase();
    let mut out = Vec::new();
    for entry in order {
        let key = entry.name.to_ascii_lowercase();
        if key == target {
            continue;
        }
        if let Some(plugins::Masters::Listed(masts)) = masters.get(&key) {
            if masts.iter().any(|m| m.eq_ignore_ascii_case(&target)) {
                out.push(entry.name.clone());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{
        mod_scan_disposition, plugin_dependency_highlights, plugin_dependents_list,
        script_scan_invalidation, ModScanDisposition,
    };
    use fnv_install::plugins::{Masters, PluginEntry};
    use std::collections::{HashMap, HashSet};

    #[test]
    fn mod_scan_restarts_on_mutation_and_stops_on_user_cancel() {
        // Row changed during scan: `bump_mod_mutation` sets `progress.cancel()` while
        // `user_cancelled` stays false, so the worker returns `cancelled = true` and `obsolete = true`.
        assert_eq!(
            mod_scan_disposition(false, true, true, false, true),
            ModScanDisposition::Restart
        );
        // Even if the scan finished cancelled without an obsolete rows key (e.g. gen bump only),
        // it must restart when the player did not click Cancel.
        assert_eq!(
            mod_scan_disposition(false, true, true, false, false),
            ModScanDisposition::Restart
        );
        // Explicit player Cancel always stops, even if a row is clicked afterwards.
        assert_eq!(
            mod_scan_disposition(true, true, true, false, true),
            ModScanDisposition::UserCancelled
        );
        // Home or game changed mid-scan: discard silently.
        assert_eq!(
            mod_scan_disposition(false, false, false, false, true),
            ModScanDisposition::Discard
        );
        // Active drag/dialog: defer until unblocked.
        assert_eq!(
            mod_scan_disposition(false, false, true, true, false),
            ModScanDisposition::Defer
        );
        // Clean completion: apply results.
        assert_eq!(
            mod_scan_disposition(false, false, true, false, false),
            ModScanDisposition::Apply
        );
    }

    #[test]
    fn script_scan_invalidation_cancels_first_run_in_flight_job() {
        assert_eq!(script_scan_invalidation(2, None, Some(1)), (false, true));
        assert_eq!(script_scan_invalidation(1, None, Some(1)), (false, false));
        assert_eq!(script_scan_invalidation(2, Some(1), Some(1)), (true, true));
        assert_eq!(script_scan_invalidation(1, Some(1), None), (false, false));
    }

    #[test]
    fn plugin_dependency_highlights_identifies_masters_and_dependents() {
        let order = vec![
            PluginEntry { name: "FalloutNV.esm".into(), active: true },
            PluginEntry { name: "Base.esp".into(), active: true },
            PluginEntry { name: "Mid.esp".into(), active: true },
            PluginEntry { name: "Child.esp".into(), active: true },
        ];
        let mut masters = HashMap::new();
        masters.insert("falloutnv.esm".into(), Masters::Listed(vec![]));
        masters.insert("base.esp".into(), Masters::Listed(vec!["FalloutNV.esm".into()]));
        masters.insert("mid.esp".into(), Masters::Listed(vec!["FalloutNV.esm".into(), "Base.esp".into()]));
        masters.insert("child.esp".into(), Masters::Listed(vec!["MID.ESP".into()]));

        let sel: HashSet<String> = ["mid.esp".to_string()].into_iter().collect();
        let (masts, deps) = plugin_dependency_highlights(&sel, &order, &masters);
        assert_eq!(masts, ["falloutnv.esm".to_string(), "base.esp".to_string()].into_iter().collect());
        assert_eq!(deps, ["child.esp".to_string()].into_iter().collect());
    }

    #[test]
    fn plugin_dependents_list_preserves_load_order_and_case_insensitivity() {
        let order = vec![
            PluginEntry { name: "FalloutNV.esm".into(), active: true },
            PluginEntry { name: "First.esp".into(), active: true },
            PluginEntry { name: "Second.esp".into(), active: false },
            PluginEntry { name: "Unrelated.esp".into(), active: true },
        ];
        let mut masters = HashMap::new();
        masters.insert("first.esp".into(), Masters::Listed(vec!["falloutnv.ESM".into()]));
        masters.insert("second.esp".into(), Masters::Listed(vec!["FALLOUTNV.ESM".into()]));
        masters.insert("unrelated.esp".into(), Masters::Listed(vec!["Other.esm".into()]));

        assert_eq!(
            plugin_dependents_list("FalloutNV.esm", &order, &masters),
            vec!["First.esp".to_string(), "Second.esp".to_string()]
        );
    }
}
