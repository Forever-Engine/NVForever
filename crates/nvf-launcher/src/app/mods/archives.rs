//! MO2-compatible Archives tab (`archives.txt` view, toggle, and priority ordering — `#7235` Wave 11a).

use super::super::*;
use std::collections::HashMap;

pub(in crate::app) fn mo2_read_only() -> bool {
    mods_warning::mo2_start(fnv_install::mo2::usvfs_loaded(), std::env::args_os().skip(1))
}

/// Deduplicates archive names case-insensitively while preserving the player's explicit order.
pub(in crate::app) fn dedup_preserve_order(names: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(names.len());
    for raw in names {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let key = trimmed.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(trimmed.to_string());
        }
    }
    out
}

pub(in crate::app) fn is_archive_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".bsa") || lower.ends_with(".ba2")
}

/// Scans `data_dir` non-recursively for `.bsa`/`.ba2` filenames (rejecting symlinks).
pub(in crate::app) fn scan_data_archives(data_dir: &Path) -> Vec<String> {
    if std::fs::symlink_metadata(data_dir).is_ok_and(|m| m.file_type().is_symlink()) {
        return Vec::new();
    }
    let Ok(rd) = std::fs::read_dir(data_dir) else {
        return Vec::new();
    };
    let mut out: Vec<String> = rd
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let meta = std::fs::symlink_metadata(&p).ok()?;
            if !meta.is_file() {
                return None;
            }
            let name = e.file_name().to_str()?.to_string();
            is_archive_file(&name).then_some(name)
        })
        .collect();
    out.sort_by_key(|a| a.to_ascii_lowercase());
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct ArchiveRow {
    pub name: String,
    pub provider: Option<String>,
    pub enabled_index: Option<usize>,
}

/// Builds the Archives tab rows:
/// 1. Every entry currently in `profile_archives` in its exact priority order.
/// 2. Any discovered `.bsa`/`.ba2` from `Data/` or enabled mods not yet in `profile_archives`.
pub(in crate::app) fn build_archive_rows(
    profile_archives: &[String],
    data_archives: &[String],
    mod_rows: &[ModRow],
    folder_files: &HashMap<String, Vec<String>>,
) -> Vec<ArchiveRow> {
    // key (lowercased filename) -> (canonical_name, provider_label)
    let mut providers: HashMap<String, (String, String)> = HashMap::new();
    for name in data_archives {
        if is_archive_file(name) {
            providers.insert(name.to_ascii_lowercase(), (name.clone(), "Data".to_string()));
        }
    }
    for row in mod_rows {
        if row.separator || !row.on {
            continue;
        }
        let Some(files) = folder_files.get(&row.name) else {
            continue;
        };
        for rel in files {
            let leaf = rel.rsplit(['/', '\\']).next().unwrap_or(rel);
            if is_archive_file(leaf) {
                providers.insert(leaf.to_ascii_lowercase(), (leaf.to_string(), row.name.clone()));
            }
        }
    }

    let ordered = dedup_preserve_order(profile_archives);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (idx, name) in ordered.into_iter().enumerate() {
        let key = name.to_ascii_lowercase();
        seen.insert(key.clone());
        let (display, provider) = match providers.get(&key) {
            Some((canon, prov)) => (canon.clone(), Some(prov.clone())),
            None => (name, None),
        };
        out.push(ArchiveRow {
            name: display,
            provider,
            enabled_index: Some(idx),
        });
    }

    let mut extra: Vec<(String, String)> = providers
        .into_iter()
        .filter(|(k, _)| !seen.contains(k))
        .map(|(_, v)| v)
        .collect();
    extra.sort_by_key(|(n, _)| n.to_ascii_lowercase());
    for (name, provider) in extra {
        out.push(ArchiveRow {
            name,
            provider: Some(provider),
            enabled_index: None,
        });
    }
    out
}

/// Toggles an archive's membership in `profile_archives`.
pub(in crate::app) fn toggle_archive(profile_archives: &mut Vec<String>, name: &str, enable: bool) -> bool {
    let key = name.to_ascii_lowercase();
    if enable {
        if profile_archives.iter().any(|a| a.eq_ignore_ascii_case(&key)) {
            return false;
        }
        profile_archives.push(name.to_string());
        true
    } else {
        let before = profile_archives.len();
        profile_archives.retain(|a| !a.eq_ignore_ascii_case(&key));
        profile_archives.len() != before
    }
}

/// Moves an archive at `from` to `to` within `profile_archives`.
pub(in crate::app) fn move_archive(profile_archives: &mut Vec<String>, from: usize, to: usize) -> bool {
    if from >= profile_archives.len() || to >= profile_archives.len() || from == to {
        return false;
    }
    let item = profile_archives.remove(from);
    profile_archives.insert(to, item);
    true
}

impl App {
    pub(in crate::app) fn archives_tab(&mut self, ui: &mut egui::Ui) {
        if self.data_archives_cache.is_none() {
            let scanned = self
                .game()
                .map(|g| scan_data_archives(&g.data))
                .unwrap_or_default();
            self.data_archives_cache = Some(scanned);
        }
        let data_archives = self.data_archives_cache.clone().unwrap_or_default();
        let rows = build_archive_rows(&self.profile_archives, &data_archives, &self.mod_rows, &self.folder_files);
        let mo2_ro = mo2_read_only();
        let enabled_count = self.profile_archives.len();

        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Archives (archives.txt)").small().color(theme::p().accent_text))
                .on_hover_text("Profile BSA/BA2 load order read by the engine (#10795). Lower rows load later.");
            ui.label(RichText::new(format!("{enabled_count} listed / {} found", rows.len())).small().color(theme::p().weak));
            if ui.add(theme::button(theme::Kind::Regular, "Reload").small()).clicked() {
                self.data_archives_cache = None;
            }
            if ui
                .add_enabled(!mo2_ro, theme::button(theme::Kind::Regular, "Add all found").small())
                .on_hover_text("Appends any unlisted archives from Data and enabled mods to archives.txt.")
                .clicked()
            {
                let mut changed = false;
                for r in &rows {
                    if r.enabled_index.is_none() && toggle_archive(&mut self.profile_archives, &r.name, true) {
                        changed = true;
                    }
                }
                if changed {
                    self.mods_dirty = true;
                }
            }
            if ui
                .add_enabled(!mo2_ro && !self.profile_archives.is_empty(), theme::button(theme::Kind::Regular, "Clear list").small())
                .on_hover_text("Clears archives.txt so the engine falls back to INI archive defaults.")
                .clicked()
            {
                self.profile_archives.clear();
                self.mods_dirty = true;
            }
        });

        ui.add(theme::text_line(&mut self.archives_find).hint_text("Filter archives or mod…").desired_width(ui.available_width()));
        let q = self.archives_find.trim().to_ascii_lowercase();
        let filtered: Vec<usize> = rows
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                q.is_empty()
                    || r.name.to_ascii_lowercase().contains(&q)
                    || r.provider.as_deref().is_some_and(|p| p.to_ascii_lowercase().contains(&q))
            })
            .map(|(i, _)| i)
            .collect();

        let mut toggle_req: Option<(String, bool)> = None;
        let mut move_req: Option<(usize, usize)> = None;
        let can_reorder = !mo2_ro && q.is_empty();
        let total_enabled = self.profile_archives.len();

        egui::ScrollArea::both().id_salt("archives-rows").auto_shrink([false, false]).show_rows(
            ui,
            24.0,
            filtered.len(),
            |ui, range| {
                for pos in range {
                    let row = &rows[filtered[pos]];
                    let mut checked = row.enabled_index.is_some();
                    ui.horizontal(|ui| {
                        let idx_str = row.enabled_index.map_or_else(|| "—".into(), |i| format!("{i:02}"));
                        ui.label(RichText::new(idx_str).small().monospace().color(theme::p().weak));
                        if ui.add_enabled(!mo2_ro, egui::Checkbox::without_text(&mut checked)).changed() {
                            toggle_req = Some((row.name.clone(), checked));
                        }
                        if row.provider.is_some() {
                            ui.label(RichText::new(&row.name).small().monospace());
                        } else {
                            ui.label(RichText::new(format!("{} (missing)", row.name)).small().monospace().color(theme::p().bad));
                        }
                        if let Some(prov) = &row.provider {
                            ui.label(RichText::new(format!("({prov})")).small().color(theme::p().weak));
                        }
                        if let Some(eidx) = row.enabled_index {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add_enabled(can_reorder && eidx + 1 < total_enabled, theme::button(theme::Kind::Regular, "Bottom").small()).clicked() {
                                    move_req = Some((eidx, total_enabled - 1));
                                }
                                if ui.add_enabled(can_reorder && eidx + 1 < total_enabled, theme::button(theme::Kind::Regular, "Down").small()).clicked() {
                                    move_req = Some((eidx, eidx + 1));
                                }
                                if ui.add_enabled(can_reorder && eidx > 0, theme::button(theme::Kind::Regular, "Up").small()).clicked() {
                                    move_req = Some((eidx, eidx - 1));
                                }
                                if ui.add_enabled(can_reorder && eidx > 0, theme::button(theme::Kind::Regular, "Top").small()).clicked() {
                                    move_req = Some((eidx, 0));
                                }
                            });
                        }
                    });
                }
            },
        );

        if let Some((name, on)) = toggle_req {
            if !mo2_ro && toggle_archive(&mut self.profile_archives, &name, on) {
                self.mods_dirty = true;
            }
        }
        if let Some((from, to)) = move_req {
            if !mo2_ro && move_archive(&mut self.profile_archives, from, to) {
                self.mods_dirty = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedup_preserve_order_keeps_explicit_order_case_insensitively() {
        let input = vec![
            "Z_Last.bsa".into(),
            "A_First.bsa".into(),
            "z_last.BSA".into(),
            "  ".into(),
            "M_Mid.ba2".into(),
        ];
        assert_eq!(dedup_preserve_order(&input), vec!["Z_Last.bsa", "A_First.bsa", "M_Mid.ba2"]);
    }

    #[test]
    fn build_archive_rows_orders_listed_first_and_resolves_mod_over_data() {
        let profile = vec!["Custom.bsa".into(), "Missing.bsa".into()];
        let data = vec!["Fallout - Textures.bsa".into(), "Custom.bsa".into()];
        let rows = vec![ModRow::module("ModA", true), ModRow::module("ModOff", false)];
        let mut files = HashMap::new();
        files.insert("ModA".into(), vec!["Data/Custom.bsa".into(), "ModA.bsa".into()]);
        files.insert("ModOff".into(), vec!["Ignored.bsa".into()]);

        let built = build_archive_rows(&profile, &data, &rows, &files);
        assert_eq!(built.len(), 4);
        assert_eq!(built[0].name, "Custom.bsa");
        assert_eq!(built[0].provider.as_deref(), Some("ModA"));
        assert_eq!(built[0].enabled_index, Some(0));
        assert_eq!(built[1].name, "Missing.bsa");
        assert_eq!(built[1].provider, None);
        assert_eq!(built[1].enabled_index, Some(1));
        assert_eq!(built[2].name, "Fallout - Textures.bsa");
        assert_eq!(built[2].enabled_index, None);
        assert_eq!(built[3].name, "ModA.bsa");
        assert_eq!(built[3].provider.as_deref(), Some("ModA"));
    }

    #[test]
    fn toggle_and_move_archive_mutate_order_safely() {
        let mut list = vec!["A.bsa".into(), "B.bsa".into(), "C.bsa".into()];
        assert!(move_archive(&mut list, 2, 0));
        assert_eq!(list, vec!["C.bsa", "A.bsa", "B.bsa"]);
        assert!(!toggle_archive(&mut list, "a.bsa", true));
        assert!(toggle_archive(&mut list, "a.bsa", false));
        assert_eq!(list, vec!["C.bsa", "B.bsa"]);
        assert!(toggle_archive(&mut list, "D.bsa", true));
        assert_eq!(list, vec!["C.bsa", "B.bsa", "D.bsa"]);
    }
}
