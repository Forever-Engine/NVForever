//! Mods page left-pane mod list, row actions, separators, drag-and-drop, and list helpers (`#7235` X1b).

use super::super::*;

/// A small warning triangle, painted, so no font has to carry the sign.
pub(in crate::app) fn warn_mark(ui: &mut egui::Ui, colour: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(14.0, 14.0), Sense::hover());
    let painter = ui.painter();
    let top = egui::pos2(rect.center().x, rect.top() + 1.0);
    let right = egui::pos2(rect.right() - 1.0, rect.bottom() - 1.0);
    let left = egui::pos2(rect.left() + 1.0, rect.bottom() - 1.0);
    painter.add(egui::Shape::convex_polygon(vec![top, right, left], colour, Stroke::NONE));
    let c = rect.center();
    painter.line_segment([egui::pos2(c.x, c.y - 2.0), egui::pos2(c.x, c.y + 2.0)], Stroke::new(1.5, theme::p().bg));
    painter.circle_filled(egui::pos2(c.x, c.y + 4.5), 0.9, theme::p().bg);
    resp
}

/// A padlock, for a row a drag leaves where it is. Its tooltip says why.
pub(in crate::app) fn lock_mark(ui: &mut egui::Ui, colour: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(14.0, 14.0), Sense::hover());
    let painter = ui.painter();
    let body = egui::Rect::from_min_size(egui::pos2(rect.left() + 3.0, rect.top() + 6.0), Vec2::new(8.0, 7.0));
    painter.rect_filled(body, CornerRadius::same(1), colour);
    let c = egui::pos2(body.center().x, body.top() - 1.0);
    let mut points = Vec::with_capacity(9);
    for step in 0..=8 {
        let a = std::f32::consts::PI + std::f32::consts::PI * step as f32 / 8.0;
        points.push(egui::pos2(c.x + 3.0 * a.cos(), c.y + 3.0 * a.sin()));
    }
    painter.add(egui::Shape::line(points, Stroke::new(1.5, colour)));
    painter.circle_filled(body.center(), 1.0, theme::p().bg);
    resp
}

/// A separator's fold triangle: pointing right while the group is folded, down while it is
/// open. A click on it toggles the fold, and it turns there.
pub(in crate::app) fn fold_mark(ui: &mut egui::Ui, folded: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(12.0, 12.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let m = motion::of(ui, &resp, !folded);
    let colour = theme::p().weak.lerp_to_gamma(theme::p().gold, m.lit);
    let turned = egui::emath::Rot2::from_angle(std::f32::consts::FRAC_PI_2 * m.on);
    let points = [Vec2::new(-2.0, -4.0), Vec2::new(3.5, 0.0), Vec2::new(-2.0, 4.0)].map(|v| rect.center() + turned * v);
    ui.painter().add(egui::Shape::convex_polygon(points.to_vec(), colour, Stroke::NONE));
    resp
}

/// One fixed-width, clipped cell of the mod table.
pub(in crate::app) fn mod_cell(ui: &mut egui::Ui, width: f32, add: impl FnOnce(&mut egui::Ui)) {
    let (cell_rect, _) = ui.allocate_exact_size(Vec2::new(width, 20.0), Sense::hover());
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(cell_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.set_clip_rect(cell_rect.intersect(child.clip_rect()));
    add(&mut child);
}


/// Moves one row. A locked row stays at its index.
pub(in crate::app) fn reorder_mods(rows: &[ModRow], from: usize, to: usize) -> Vec<ModRow> {
    if from >= rows.len() || to >= rows.len() || rows[from].locked {
        return rows.to_vec();
    }
    let mut moved = rows.to_vec();
    let row = moved.remove(from);
    moved.insert(to, row);
    let unlocked: Vec<ModRow> = moved.into_iter().filter(|r| !r.locked).collect();
    let mut unlocked = unlocked.into_iter();
    rows.iter().map(|row| if row.locked { row.clone() } else { unlocked.next().unwrap_or_else(|| row.clone()) }).collect()
}


/// Whether a folded separator covers the row at `index`: the nearest separator above it is
/// folded. A separator itself is never covered.
#[cfg(test)]
pub(in crate::app) fn folded_below(rows: &[ModRow], index: usize) -> bool {
    rows.get(index).is_some_and(|r| !r.separator) && rows[..index.min(rows.len())].iter().rev().find(|r| r.separator).is_some_and(|sep| sep.collapsed)
}

/// Collapses (`collapsed` true) or expands every separator in `rows`; mods are left as
/// they are. Whether any separator changed.
pub(in crate::app) fn fold_all(rows: &mut [ModRow], collapsed: bool) -> bool {
    let mut changed = false;
    for row in rows.iter_mut().filter(|r| r.separator && r.collapsed != collapsed) {
        row.collapsed = collapsed;
        changed = true;
    }
    changed
}

/// `rows` with the separator at `from` and the mods under it moved to the gap before row
/// `gap` (0 to `rows.len()`, both taken from the list as it is on the page). A drop inside
/// its own group leaves the list as it is. Locked mods inside the group move with it: the
/// group is one row to the page.
pub(in crate::app) fn move_group(rows: &[ModRow], from: usize, gap: usize) -> Vec<ModRow> {
    if rows.get(from).is_none_or(|r| !r.separator) {
        return rows.to_vec();
    }
    let end = rows[from + 1..].iter().position(|r| r.separator).map_or(rows.len(), |i| from + 1 + i);
    if gap > from && gap < end {
        return rows.to_vec();
    }
    let mut moved = rows.to_vec();
    let group: Vec<ModRow> = moved.drain(from..end).collect();
    let at = if gap >= end { gap - group.len() } else { gap }; // `gap <= from` lands above the group.
    let at = at.min(moved.len());
    for (i, row) in group.into_iter().enumerate() {
        moved.insert(at + i, row);
    }
    moved
}

pub(in crate::app) fn insertion_index(centers: &[f32], y: f32) -> usize {
    centers.iter().filter(|c| **c < y).count()
}

/// The index row `from` ends at when dropped into gap `gap` (taken out first, so a gap below
/// it is one less).
pub(in crate::app) fn move_target(from: usize, gap: usize) -> usize {
    if gap > from {
        gap - 1
    } else {
        gap
    }
}


/// Computes compact flag tokens (`"Plug BSA DLL INI Hid Note Lock"`) and tooltip lines for a mod row.
pub(in crate::app) fn compute_mod_flags(
    files: &[String],
    top_level: &[String],
    plugins: &[String],
    note: &str,
    meta: Option<&scan::ModMetaIni>,
    locked: bool,
) -> (String, Vec<String>) {
    let mut tags = Vec::new();
    let mut details = Vec::new();
    if !plugins.is_empty() {
        tags.push("Plug");
        let preview = preview_list(plugins, 3);
        details.push(format!("Plugins: {} ({preview})", plugins.len()));
    }
    let bsas = crate::modlist::bsa_names(files);
    if !bsas.is_empty() {
        tags.push("BSA");
        let preview = preview_list(&bsas, 3);
        details.push(format!("Archives: {} ({preview})", bsas.len()));
    }
    let mut dlls: Vec<String> = Vec::new();
    let mut seen_dll: HashSet<String> = HashSet::new();
    for entry in files.iter().chain(top_level.iter()) {
        let base = entry.rsplit(['/', '\\']).next().unwrap_or(entry);
        let lower = base.to_ascii_lowercase();
        if lower.ends_with(".dll") && seen_dll.insert(lower) {
            dlls.push(base.to_string());
        }
    }
    if !dlls.is_empty() {
        dlls.sort_by_key(|s| s.to_ascii_lowercase());
        tags.push("DLL");
        let preview = preview_list(&dlls, 3);
        details.push(format!("DLLs: {} ({preview})", dlls.len()));
    }
    let mut ini_count = 0usize;
    let mut seen_ini: HashSet<String> = HashSet::new();
    for f in files {
        let lower = f.to_ascii_lowercase();
        if lower.ends_with(".ini") && !crate::modlist::is_mo2_meta(&lower) && seen_ini.insert(lower) {
            ini_count += 1;
        }
    }
    for name in top_level {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".ini") && !crate::modlist::is_mo2_meta(&lower) && seen_ini.insert(lower) {
            ini_count += 1;
        }
    }
    if ini_count > 0 {
        tags.push("INI");
        details.push(format!("INI files: {ini_count}"));
    }
    let hidden_count = files
        .iter()
        .filter(|p| p.split(['/', '\\']).any(|seg| seg.to_ascii_lowercase().ends_with(".mohidden")))
        .count();
    if hidden_count > 0 {
        tags.push("Hid");
        details.push(format!("Hidden files: {hidden_count} (.mohidden)"));
    }
    if !note.trim().is_empty() || meta.is_some_and(|m| !m.comments.is_empty() || !m.notes.is_empty()) {
        tags.push("Note");
        details.push("Has note / meta comment".into());
    }
    if locked {
        tags.push("Lock");
        details.push("Locked: stays in place when dragging".into());
    }
    (tags.join(" "), details)
}

fn preview_list(items: &[String], max: usize) -> String {
    if items.len() <= max {
        items.join(", ")
    } else {
        format!("{}, +{} more", items[..max].join(", "), items.len() - max)
    }
}

/// Maps mods that override (`beats_selected`) or are overridden by (`loses_to_selected`)
/// any currently selected mod, excluding mods that are themselves selected.
pub(in crate::app) fn selected_conflict_highlights(
    selected: &HashSet<String>,
    clashes: &HashMap<String, Vec<Clash>>,
) -> (HashMap<String, Vec<String>>, HashMap<String, Vec<String>>) {
    let mut beats_selected: HashMap<String, Vec<String>> = HashMap::new();
    let mut loses_to_selected: HashMap<String, Vec<String>> = HashMap::new();
    for sel in selected {
        let Some(notes) = clashes.get(sel) else { continue };
        for clash in notes {
            if selected.contains(&clash.other) {
                continue;
            }
            let target = if clash.wins {
                loses_to_selected.entry(clash.other.clone()).or_default()
            } else {
                beats_selected.entry(clash.other.clone()).or_default()
            };
            target.push(sel.clone());
        }
    }
    for list in beats_selected.values_mut().chain(loses_to_selected.values_mut()) {
        list.sort_by_key(|s| s.to_ascii_lowercase());
        list.dedup();
    }
    (beats_selected, loses_to_selected)
}

impl App {
    /// Rebuilds the O(N) [`ModRowCache`] whenever rows, scan results, tags, or compat data changed.
    pub(in crate::app) fn ensure_row_cache(&mut self) {
        if !self.row_cache_dirty && self.mod_row_cache.rows.len() == self.mod_rows.len() {
            return;
        }
        let missing = &self.mod_missing;
        let types = &self.folder_types;
        let clash_counts = &self.clash_counts;
        let folder_counts = &self.folder_counts;
        let folder_files = &self.folder_files;
        let folder_top_level = &self.folder_top_level;
        let row_plugins = &self.row_plugins;
        let notes = &self.mod_notes;
        let folder_meta = &self.folder_meta;
        let folder_installed = &self.folder_installed;
        let tags = &self.mod_tags;
        let compat = &self.mod_compat;
        self.mod_row_cache = crate::mods_table::ModRowCache::rebuild(&self.mod_rows, |_, row| {
            let key = row.name.to_ascii_lowercase();
            let joined_tags = tags.get(&key).map(|v| v.join(", ")).unwrap_or_default();
            let missing_folder = missing.contains(&key);
            let kind = types.get(&row.name).copied().unwrap_or("");
            let (wins, loses, _, _) = clash_counts.get(&row.name).copied().unwrap_or((0, 0, 0, 0));
            let plugins = folder_counts.get(&row.name).copied().unwrap_or(0);
            let (rank, badge, search_text) = match compat.get(&row.name) {
                Some(a) => {
                    let mut extra = a.summary.clone();
                    for b in &a.binaries {
                        extra.push(' ');
                        extra.push_str(b);
                    }
                    for d in &a.details {
                        extra.push(' ');
                        extra.push_str(d);
                    }
                    (a.status.severity_rank(), a.badge.clone(), extra)
                }
                None => (nvf_settings_layout::mod_runtime::CompatStatus::Untested.severity_rank(), "Untested".into(), String::new()),
            };
            let files = folder_files.get(&row.name).map(Vec::as_slice).unwrap_or(&[]);
            let top_level = folder_top_level.get(&row.name).map(Vec::as_slice).unwrap_or(&[]);
            let plugs = row_plugins.get(&row.name).map(Vec::as_slice).unwrap_or(&[]);
            let note = notes.get(&row.name).map(String::as_str).unwrap_or("");
            let meta = folder_meta.get(&row.name);
            let (flags_text, flags_detail) = compute_mod_flags(files, top_level, plugs, note, meta, row.locked);
            let version_raw = meta.map(|m| m.version.clone()).unwrap_or_default();
            let version = scan::format_mod_version(&version_raw);
            let newest_version = meta.map(|m| m.newest_version.clone()).unwrap_or_default();
            let (installed, installed_sort) = folder_installed.get(&row.name).cloned().unwrap_or_default();
            crate::mods_table::RowCacheInput {
                joined_tags,
                missing_folder,
                folder_kind: kind,
                clash_counts: (wins, loses),
                compat_rank: rank,
                compat_badge: badge,
                compat_search_text: search_text,
                flags_text,
                flags_detail,
                version,
                version_raw,
                newest_version,
                installed,
                installed_sort,
                plugin_count: plugins,
            }
        });
        self.row_cache_dirty = false;
    }

    /// Jumps to `mod_name` in the virtualized Mods list: expands any collapsed enclosing separator,
    /// clears only conflicting search/filter groups (with a brief status note), selects the mod,
    /// and schedules an exact scroll offset jump on the next frame.
    pub(in crate::app) fn jump_to_mod(&mut self, mod_name: &str) {
        let Some(target_idx) = self.mod_rows.iter().position(|r| !r.separator && r.name.eq_ignore_ascii_case(mod_name)) else {
            return;
        };
        let actual_name = self.mod_rows[target_idx].name.clone();
        // Auto-expand any collapsed parent separator above target_idx.
        if let Some(sep_idx) = self.mod_rows[..target_idx].iter().rposition(|r| r.separator) {
            if self.mod_rows[sep_idx].collapsed {
                self.mod_rows[sep_idx].collapsed = false;
                self.mods_dirty = true;
                self.row_cache_dirty = true;
            }
        }
        self.ensure_row_cache();
        let summary = &self.mod_row_cache.rows[target_idx];
        let note_text = self.mod_notes.get(&actual_name).map(String::as_str).unwrap_or("");
        let row_tags = self.mod_tags.get(&actual_name.to_ascii_lowercase()).map(Vec::as_slice).unwrap_or(&[]);
        let compat_status = self.mod_compat.get(&actual_name).map(|a| a.status);
        if let Some(cleared) = self.mod_filters.clear_conflicting_for(
            &mut self.mod_find,
            &self.mod_rows[target_idx],
            summary,
            note_text,
            row_tags,
            compat_status,
        ) {
            self.message = Some((cleared, false));
        }
        self.mod_selected.click(crate::mod_select::ClickKind::Plain, &actual_name, &[actual_name.as_str()]);
        self.mod_jump_target = Some(actual_name);
    }

    fn persist_mod_table(&mut self) {
        let owned = self.mod_table.to_ini_pairs();
        let borrowed: Vec<(&str, &str)> = owned.iter().map(|(k, v)| (*k, v.as_str())).collect();
        self.save_launcher_keys(&borrowed);
    }

    fn all_mod_tags_sorted(&self) -> Vec<String> {
        let mut set: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for list in self.mod_tags.values() {
            for tag in list {
                let t = tag.trim();
                if !t.is_empty() {
                    set.insert(t.to_string());
                }
            }
        }
        set.into_iter().collect()
    }

    pub(in crate::app) fn mod_column(&mut self, ui: &mut egui::Ui) {
        self.ensure_row_cache();
        let mods_on = self.mod_rows.iter().filter(|r| !r.separator && r.on).count();
        let mods_all = self.mod_rows.iter().filter(|r| !r.separator).count();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Mod list").small().color(theme::p().accent_text)).on_hover_text("Right-click a mod. Double-click a separator to rename it.");
            ui.label(RichText::new(format!("{mods_on} on / {mods_all}")).small().color(theme::p().weak)).on_hover_text("Enabled mods, and every mod in the list.");
        });
        let all_tags = self.all_mod_tags_sorted();
        super::filters::render_filter_toolbar(ui, &mut self.mod_find, &mut self.find_focus, &mut self.mod_filters, &all_tags);
        self.mod_rename_line(ui);
        self.mod_recycle_line(ui);
        self.sep_colour_line(ui);

        if self.mod_rows.is_empty() {
            ui.label(RichText::new("No mods in the mods folder.").small().color(theme::p().weak));
            return;
        }

        let mod_find = self.mod_find.trim().to_ascii_lowercase();
        let filtering = !mod_find.is_empty() || self.mod_filters.is_active();
        let allow_drag = !filtering && crate::mods_table::allows_drag(self.mod_table.sort);

        // Build visible & view-sorted indices without ever mutating canonical `self.mod_rows`.
        let visible = crate::mods_table::visible_indices(&self.mod_rows, filtering, |i, row| {
            let summary = self.mod_row_cache.rows.get(i).cloned().unwrap_or_default();
            let note = self.mod_notes.get(&row.name).map(String::as_str).unwrap_or("");
            let row_tags = self.mod_tags.get(&row.name.to_ascii_lowercase()).map(Vec::as_slice).unwrap_or(&[]);
            let compat_status = self.mod_compat.get(&row.name).map(|a| a.status);
            self.mod_filters.matches(&mod_find, row, &summary, note, row_tags, compat_status)
        });
        let display_indices = crate::mods_table::display_order(&self.mod_rows, &self.mod_row_cache, &visible, self.mod_table.sort);
        let jump_pos = self.mod_jump_target.take().and_then(|target| {
            display_indices.iter().position(|&idx| !self.mod_rows[idx].separator && self.mod_rows[idx].name.eq_ignore_ascii_case(&target))
        });

        // The mod the picked plugin's origin names (the Origin column), on or off.
        let marked = self.picked_plugin.clone().and_then(|key| {
            let in_data = self.data_plugins.contains_key(&key);
            match self.plugin_origin(&key, in_data) {
                Some(Origin::Mod(name) | Origin::Off(name)) => Some(name),
                _ => None,
            }
        });

        let n = self.mod_rows.len();
        let mut toggled: Option<(usize, bool)> = None;
        let mut fold_toggle: Option<usize> = None;
        let mut clicked_row: Option<(usize, bool, bool)> = None;
        let mut right_clicked: Option<usize> = None;
        let mut menu: Option<ModAct> = None;
        let mut drag_started: Option<usize> = None;
        let mut list_origin_y: Option<f32> = None;
        let mut list_left_x: f32 = 0.0;
        let mut list_right_x: f32 = 0.0;
        let fold_all_state = (
            self.mod_rows.iter().any(|r| r.separator && !r.collapsed),
            self.mod_rows.iter().any(|r| r.separator && r.collapsed),
        );
        let can_undo = self.drag_undo.is_some();
        let (beats_selected, loses_to_selected) = selected_conflict_highlights(&self.mod_selected.selected, &self.clashes);

        let mut mod_table = std::mem::take(&mut self.mod_table);
        let out = crate::mods_table::render_virtual_table(
            ui,
            "mod-folders-virtual",
            &mut mod_table,
            &display_indices,
            jump_pos,
            |ui, display_pos, i, col_widths| {
                if display_pos == 0 {
                    list_origin_y = Some(ui.max_rect().top());
                } else if list_origin_y.is_none() {
                    list_origin_y = Some(ui.max_rect().top() - display_pos as f32 * crate::mods_table::ROW_STRIDE);
                }
                list_left_x = ui.max_rect().left();
                list_right_x = ui.max_rect().right();

                let row_data = &self.mod_rows[i];
                let name = row_data.name.clone();
                let separator = row_data.separator;
                let locked = row_data.locked;
                let mut on = row_data.on;
                let dragged = self.mod_drag == Some(i);
                let shown = marked.as_deref() == Some(name.as_str());
                let selected = self.mod_selected.contains(&name);
                let overrides_sel = (!separator && !dragged && !shown && !selected)
                    .then(|| beats_selected.get(&name))
                    .flatten();
                let overridden_by_sel = (!separator && !dragged && !shown && !selected)
                    .then(|| loses_to_selected.get(&name))
                    .flatten();
                let (fill, stroke) = if dragged || shown || selected {
                    (
                        theme::p().selected,
                        Stroke::new(1.0, if (shown || selected) && !dragged { theme::p().gold } else { theme::p().gold_dim }),
                    )
                } else if overrides_sel.is_some() {
                    (
                        theme::p().card.lerp_to_gamma(theme::p().winner, 0.18),
                        Stroke::new(1.0, theme::p().winner.gamma_multiply(0.75)),
                    )
                } else if overridden_by_sel.is_some() {
                    (
                        theme::p().card.lerp_to_gamma(theme::p().loser, 0.18),
                        Stroke::new(1.0, theme::p().loser.gamma_multiply(0.75)),
                    )
                } else {
                    (theme::p().card, Stroke::NONE)
                };
                let summary = self.mod_row_cache.rows.get(i).cloned().unwrap_or_default();
                let warning = self.folder_warnings.get(&name).copied().unwrap_or("");
                let (wins, loses, won_files, lost_files) = self.clash_counts.get(&name).copied().unwrap_or((0, 0, 0, 0));
                let source = self.mod_sources.get(&name).cloned();
                let meta_info = self.folder_meta.get(&name);
                let shared = self.shared_paths(&name);
                let folded = row_data.collapsed;
                let plugin_only = self.plugin_only_folder.as_deref() == Some(name.as_str());

                let mut row_box_changed = false;
                let mut row_fold_clicked = false;

                let row_resp = ui.scope_builder(
                    egui::UiBuilder::new().id_salt(("mod-folder", i)).sense(Sense::click_and_drag()),
                    |ui| {
                        let stroke_px = if stroke == Stroke::NONE { 0 } else { 1 };
                        Frame::new()
                            .fill(theme::box_fill(ui, fill))
                            .stroke(stroke)
                            .corner_radius(theme::p().radius(4))
                            .inner_margin(Margin::symmetric((MOD_COL_MARGIN as i8) - stroke_px, 1))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.spacing_mut().item_spacing.x = MOD_COL_GAP;
                                ui.horizontal(|ui| {
                                    let (grip, _) = ui.allocate_exact_size(Vec2::new(MOD_COL_GRIP, 20.0), Sense::hover());
                                    let c = if dragged { theme::p().gold } else { theme::p().weak };
                                    for k in [-4.0, 0.0, 4.0] {
                                        let y = grip.center().y + k;
                                        ui.painter().line_segment([egui::pos2(grip.left() + 1.0, y), egui::pos2(grip.right() - 1.0, y)], Stroke::new(1.5, c));
                                    }
                                    if separator {
                                        let colour = self.mod_rows[i].colour.map(|[red, green, blue]| Color32::from_rgb(red, green, blue)).unwrap_or(theme::p().separator);
                                        let group = summary.separator_group_count;
                                        mod_cell(ui, MOD_COL_BOX, |ui| {
                                            if fold_mark(ui, folded).clicked() {
                                                row_fold_clicked = true;
                                            }
                                        });
                                        let label = ui.add(egui::Label::new(RichText::new(format!("— {name}")).color(colour)).truncate());
                                        label.on_hover_text("Separator. Not a mod. Double-click to rename it; drag it to move its group.");
                                        if group > 0 {
                                            let text = if folded { format!("{group} collapsed") } else { format!("{group} mods") };
                                            let why = if folded {
                                                "The mods under this separator are hidden. Click the arrow to expand it."
                                            } else {
                                                "The mods under this separator. Click the arrow to collapse it."
                                            };
                                            ui.label(RichText::new(text).small().color(theme::p().weak)).on_hover_text(why);
                                        }
                                    } else {
                                        mod_cell(ui, MOD_COL_BOX, |ui| {
                                            if ui.checkbox(&mut on, "").changed() {
                                                row_box_changed = true;
                                            }
                                        });
                                        for &(col, w) in col_widths {
                                            mod_cell(ui, w, |ui| match col {
                                                crate::mods_table::ModCol::Name => {
                                                    // Keep compact status badges anchored on the right so long names truncate
                                                    // into the remaining width without overflowing into adjacent columns.
                                                    let has_badge = locked || summary.missing_folder || !warning.is_empty() || shown;
                                                    if has_badge {
                                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                            if shown {
                                                                ui.label(RichText::new("clicked plugin").small().color(theme::p().accent_text))
                                                                    .on_hover_text("The plugin you clicked is in this mod.");
                                                            }
                                                            if summary.missing_folder {
                                                                ui.label(RichText::new("missing").small().color(theme::p().bad))
                                                                    .on_hover_text("This mod's folder is not in the mods folder. It keeps its place and its plugins' places until you remove it.");
                                                            } else if !warning.is_empty() {
                                                                let why = if warning == "empty" { "This folder is empty." } else { "This folder has no game files." };
                                                                warn_mark(ui, theme::p().bad).on_hover_text(why);
                                                            }
                                                            if locked {
                                                                lock_mark(ui, theme::p().weak).on_hover_text("Locked: a drag leaves this row where it is.");
                                                            }
                                                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                                                let label = ui.add(egui::Label::new(RichText::new(&name).strong()).truncate());
                                                                if let Some(from) = &source {
                                                                    label.on_hover_text(from.clone());
                                                                }
                                                            });
                                                        });
                                                    } else {
                                                        let label = ui.add(egui::Label::new(RichText::new(&name).strong()).truncate());
                                                        if let Some(from) = &source {
                                                            label.on_hover_text(from.clone());
                                                        }
                                                    }
                                                }
                                                crate::mods_table::ModCol::Type => {
                                                    if !summary.folder_kind.is_empty() {
                                                        let why = match summary.folder_kind {
                                                            "data" => "Files the game reads below Data.",
                                                            "game-root" => "Files that sit beside the game's program (a .dll, an .ini, an .exe).",
                                                            "data+game-root" => "Both: Data files, and files beside the game's program.",
                                                            "linked" => "A folder the launcher reads where it is, not from the mods folder.",
                                                            _ => "",
                                                        };
                                                        let colour = if summary.folder_kind == "linked" { theme::p().gold } else { theme::p().weak };
                                                        ui.add(egui::Label::new(RichText::new(summary.folder_kind).small().color(colour)).truncate()).on_hover_text(why);
                                                    }
                                                }
                                                crate::mods_table::ModCol::Tags => {
                                                    if !summary.joined_tags.is_empty() {
                                                        ui.add(egui::Label::new(RichText::new(&summary.joined_tags).small().color(theme::p().weak)).truncate())
                                                            .on_hover_text(&summary.joined_tags);
                                                    }
                                                }
                                                crate::mods_table::ModCol::Conflicts => {
                                                    if wins + loses > 0 || overrides_sel.is_some() || overridden_by_sel.is_some() {
                                                        let colour = if loses > 0 { theme::p().loser } else { theme::p().winner };
                                                        let mut tip = format!("{wins} other mods whose copy of a shared file is skipped for this one, {loses} whose copy is used instead of it. {won_files} files won, {lost_files} lost. The paths are in the Conflicts tab.");
                                                        if let Some(list) = overrides_sel {
                                                            tip.push_str(&format!("\nOverrides selected: {}", list.join(", ")));
                                                        }
                                                        if let Some(list) = overridden_by_sel {
                                                            tip.push_str(&format!("\nOverwritten by selected: {}", list.join(", ")));
                                                        }
                                                        ui.add(egui::Label::new(RichText::new(format!("wins {wins} · loses {loses}")).small().color(colour)).truncate())
                                                            .on_hover_text(tip);
                                                    }
                                                }
                                                crate::mods_table::ModCol::Compat => {
                                                    if !summary.compat_badge.is_empty() {
                                                        let colour = super::compat_tab::status_color_for_rank(summary.compat_rank);
                                                        let comp = self.mod_compat.get(&name);
                                                        ui.add(egui::Label::new(RichText::new(&summary.compat_badge).small().color(colour)).truncate())
                                                            .on_hover_ui(|ui| {
                                                                if let Some(comp) = comp {
                                                                    ui.label(RichText::new(&comp.summary).strong());
                                                                    if !comp.details.is_empty() {
                                                                        ui.add_space(4.0);
                                                                        for line in &comp.details {
                                                                            ui.label(RichText::new(line).small().color(theme::p().weak));
                                                                        }
                                                                    }
                                                                } else {
                                                                    ui.label(RichText::new(&summary.compat_badge).strong());
                                                                }
                                                            });
                                                    }
                                                }
                                                crate::mods_table::ModCol::Flags => {
                                                    if !summary.flags_text.is_empty() {
                                                        let details = &summary.flags_detail;
                                                        ui.add(egui::Label::new(RichText::new(&summary.flags_text).small().color(theme::p().weak)).truncate())
                                                            .on_hover_ui(|ui| {
                                                                ui.label(RichText::new("Flags").strong());
                                                                for line in details {
                                                                    ui.label(RichText::new(line).small().color(theme::p().weak));
                                                                }
                                                            });
                                                    }
                                                }
                                                crate::mods_table::ModCol::Version => {
                                                    if !summary.version.is_empty() {
                                                        ui.add(egui::Label::new(RichText::new(&summary.version).small().color(theme::p().weak)).truncate())
                                                            .on_hover_ui(|ui| {
                                                                ui.label(RichText::new(&summary.version).strong());
                                                                if !summary.version_raw.is_empty() && summary.version_raw != summary.version {
                                                                    ui.label(RichText::new(format!("meta.ini version: {}", summary.version_raw)).small().color(theme::p().weak));
                                                                }
                                                                if !summary.newest_version.is_empty() && summary.newest_version != summary.version_raw {
                                                                    ui.label(RichText::new(format!("Recorded newest in meta.ini: {}", summary.newest_version)).small().color(theme::p().weak));
                                                                }
                                                                if let Some(m) = meta_info {
                                                                    if let Some(id) = m.mod_id {
                                                                        ui.label(RichText::new(format!("Nexus mod ID: {id}")).small().color(theme::p().weak));
                                                                    }
                                                                    if !m.installation_file.is_empty() {
                                                                        ui.label(RichText::new(format!("Archive: {}", m.installation_file)).small().color(theme::p().weak));
                                                                    }
                                                                }
                                                            });
                                                    }
                                                }
                                                crate::mods_table::ModCol::Installed => {
                                                    if !summary.installed.is_empty() {
                                                        let mut tip = String::new();
                                                        if let Some(from) = &source {
                                                            tip.push_str(from);
                                                        } else if let Some(m) = meta_info {
                                                            if !m.installation_file.is_empty() {
                                                                tip.push_str(&format!("Archive: {}", m.installation_file));
                                                            }
                                                        }
                                                        if !summary.installed_sort.is_empty() {
                                                            if !tip.is_empty() {
                                                                tip.push('\n');
                                                            }
                                                            tip.push_str(&summary.installed_sort);
                                                        }
                                                        let resp = ui.add(egui::Label::new(RichText::new(&summary.installed).small().monospace().color(theme::p().weak)).truncate());
                                                        if !tip.is_empty() {
                                                            resp.on_hover_text(tip);
                                                        }
                                                    }
                                                }
                                                crate::mods_table::ModCol::Priority => {
                                                    if let Some(ord) = summary.priority {
                                                        let prio = crate::modlist::priority(ord);
                                                        ui.label(RichText::new(prio.to_string()).small().monospace().color(theme::p().weak))
                                                            .on_hover_text("Priority. A higher number sits lower and wins a loose-file conflict.");
                                                    }
                                                }
                                                crate::mods_table::ModCol::Plugins => {
                                                    if summary.plugin_count > 0 {
                                                        ui.label(RichText::new(summary.plugin_count.to_string()).small().color(theme::p().weak))
                                                            .on_hover_text("Plugins in this folder.");
                                                    }
                                                }
                                            });
                                        }
                                    }
                                });
                            });
                    },
                );

                if row_box_changed {
                    toggled = Some((i, on));
                }
                if row_fold_clicked {
                    fold_toggle = Some(i);
                }
                let resp = row_resp.response;
                resp.container_context_menu(|ui| {
                    Self::mod_row_menu(ui, on, i, n, !shared.is_empty(), locked, separator, folded, fold_all_state, plugin_only, &shared, can_undo, &mut menu);
                });
                if resp.secondary_clicked() && !separator {
                    right_clicked = Some(i);
                }
                if separator && resp.double_clicked() {
                    menu = Some(ModAct::RenameSeparator(i));
                }
                if resp.clicked() && !separator {
                    let (ctrl, shift) = ui.input(|inp| (inp.modifiers.ctrl || inp.modifiers.command, inp.modifiers.shift));
                    clicked_row = Some((i, ctrl, shift));
                }
                if allow_drag && resp.drag_started_by(egui::PointerButton::Primary) && !locked {
                    drag_started = Some(i);
                }
                if allow_drag {
                    let _ = resp.on_hover_cursor(egui::CursorIcon::Grab);
                }
            },
        );
        self.mod_table = mod_table;

        for act in out.actions {
            match act {
                crate::mods_table::TableAction::Persist | crate::mods_table::TableAction::Reset => {
                    self.persist_mod_table();
                }
                crate::mods_table::TableAction::SortChanged(_) => {}
            }
        }
        if let Some((i, on)) = toggled {
            self.set_mod_on(i, on);
        }
        if let Some(i) = fold_toggle {
            self.mod_rows[i].collapsed = !self.mod_rows[i].collapsed;
            self.mods_dirty = true;
            self.row_cache_dirty = true;
        }
        if let Some(i) = right_clicked {
            let name = self.mod_rows[i].name.clone();
            self.mod_selected.right_click(&name);
        }
        if let Some((i, ctrl, shift)) = clicked_row {
            let name = self.mod_rows[i].name.clone();
            let visible_names = crate::mods_table::visible_mod_names(&self.mod_rows, &display_indices);
            self.mod_selected.click(crate::mod_select::ClickKind::from_modifiers(ctrl, shift), &name, &visible_names);
        }
        if let Some(i) = drag_started {
            self.mod_drag = Some(i);
        }
        if allow_drag {
            if let Some(from) = self.mod_drag {
                let ctx = ui.ctx().clone();
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                if let (Some(pos), Some(origin_y)) = (ctx.pointer_latest_pos(), list_origin_y) {
                    let gap = crate::mods_table::drag_gap_to_canonical(&display_indices, n, pos.y, origin_y, crate::mods_table::ROW_STRIDE);
                    let slot = display_indices.iter().position(|&idx| idx == gap).unwrap_or(display_indices.len());
                    let indicator_y = origin_y + slot as f32 * crate::mods_table::ROW_STRIDE;
                    let body_clip = out.body_rect.intersect(ui.clip_rect());
                    if indicator_y >= body_clip.top() - 1.0 && indicator_y <= body_clip.bottom() + 1.0 {
                        let x0 = list_left_x.max(body_clip.left());
                        let x1 = list_right_x.min(body_clip.right());
                        if x1 > x0 {
                            ui.painter().with_clip_rect(body_clip).line_segment(
                                [egui::pos2(x0, indicator_y), egui::pos2(x1, indicator_y)],
                                Stroke::new(2.0, theme::p().gold),
                            );
                        }
                    }
                    ctx.request_repaint();
                    if !ctx.input(|inp| inp.pointer.any_down()) {
                        self.mod_drag = None;
                        let prior = self.mod_rows.clone();
                        let next = if prior.get(from).is_some_and(|r| r.separator) {
                            move_group(&prior, from, gap)
                        } else {
                            reorder_mods(&prior, from, move_target(from, gap))
                        };
                        if next != prior {
                            self.drag_undo = Some(prior);
                            self.mod_rows = next;
                            self.bump_mod_mutation();
                            self.mods_dirty = true;
                            self.recompute_clashes();
                        }
                    }
                }
            }
        } else {
            self.mod_drag = None;
        }
        if let Some(act) = menu {
            match act {
                ModAct::CheckScripts(index) => {
                    let targets = if let Some(row) = self.mod_rows.get(index) {
                        if self.mod_selected.contains(&row.name) && self.mod_selected.len() > 1 {
                            self.mod_selected.selected.iter().cloned().collect()
                        } else {
                            vec![row.name.clone()]
                        }
                    } else {
                        Vec::new()
                    };
                    if !targets.is_empty() {
                        self.start_script_scan(ui.ctx(), Some(targets));
                    }
                }
                other => self.apply_mod_act(other),
            }
        }
    }


    pub(in crate::app) fn set_mod_on(&mut self, index: usize, on: bool) {
        let Some(row) = self.mod_rows.get(index) else { return };
        if row.separator || row.on == on {
            return;
        }
        if !on {
            self.disable_mod_rows(&[index]);
            return;
        }
        let folder = row.name.clone();
        self.mod_rows[index].on = true;
        self.bump_mod_mutation();
        let keys: HashSet<String> = self.plugin_home.iter().filter(|(_, owned)| *owned == &folder).map(|(key, _)| key.clone()).collect();
        let remembered = self.plugin_ticks.get(&folder).cloned();
        if let Some(home) = self.home.clone() {
            let mods_dir = home.mods();
            let mod_dir = fnv_install::child_ci(&mods_dir, &folder).unwrap_or_else(|| mods_dir.join(&folder));
            let mut names: Vec<String> = plugins::plugins_in_tree(&mod_dir).into_iter().map(|(n, _)| n).collect();
            let gone = self.mod_missing.contains(&folder.to_ascii_lowercase());
            if gone {
                names = keys.iter().cloned().collect();
            }
            if let Some(list) = &mut self.mods {
                // A missing mod's plugins have no file: only lines already there are ticked.
                apply_tick_to_plugin_list(list, &names, gone, remembered.as_ref());
            }
        }
        self.mods_dirty = true;
        self.recompute_clashes();
    }

    fn disable_mod_rows(&mut self, indexes: &[usize]) {
        let mut targets = Vec::new();
        for &index in indexes {
            if let Some(row) = self.mod_rows.get_mut(index) {
                if !row.separator && row.on {
                    row.on = false;
                    targets.push(row.name.clone());
                }
            }
        }
        if targets.is_empty() {
            return;
        }
        self.bump_mod_mutation();
        let game = self.game();
        let mut sets_per_target: Vec<Option<(HashSet<String>, HashSet<String>)>> = vec![None; targets.len()];
        let mut unscanned_positions = Vec::new();
        let mut unscanned_folders = Vec::new();
        for (pos, folder) in targets.iter().enumerate() {
            let folder_scanned = self.notes_gen > 0
                && (self.row_plugins.contains_key(folder)
                    || self.mod_missing.contains(&folder.to_ascii_lowercase()));
            if folder_scanned {
                sets_per_target[pos] = Some(untick_plugin_keys_scanned(
                    folder,
                    &self.row_plugins,
                    &self.mod_missing,
                    &self.plugin_home,
                    &self.mod_rows,
                    &self.overwrite_plugins,
                    &self.loose_plugins,
                    game.as_ref(),
                ));
            } else {
                unscanned_positions.push(pos);
                unscanned_folders.push(folder.as_str());
            }
        }
        if !unscanned_folders.is_empty() {
            let batch_sets = if let Some(home) = self.home.as_ref() {
                untick_batch_keys_from_disk_with(home, game.as_ref(), &self.mod_rows, &unscanned_folders, |_| {})
            } else {
                vec![(HashSet::new(), HashSet::new()); unscanned_folders.len()]
            };
            for (pos, pair) in unscanned_positions.into_iter().zip(batch_sets) {
                sets_per_target[pos] = Some(pair);
            }
        }
        let target_sets: Vec<(String, HashSet<String>, HashSet<String>)> = targets
            .into_iter()
            .zip(sets_per_target)
            .map(|(folder, pair)| {
                let (owned, to_untick) = pair.unwrap_or_default();
                (folder, owned, to_untick)
            })
            .collect();
        if let Some(list) = &mut self.mods {
            // Remember all currently-active owned plugins (including shared ones) before
            // unticking anything so re-enabling later never turns a shared plugin off.
            for (folder, remembered) in apply_batch_disable_to_plugin_list(list, &target_sets) {
                self.plugin_ticks.insert(folder, remembered);
            }
        } else {
            for (folder, _, _) in target_sets {
                self.plugin_ticks.insert(folder, HashSet::new());
            }
        }
        self.mods_dirty = true;
        self.recompute_clashes();
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn mod_row_menu(ui: &mut egui::Ui, _on: bool, index: usize, count: usize, shared: bool, locked: bool, separator: bool, folded: bool, fold_all: (bool, bool), filtering: bool, paths: &str, can_undo: bool, act: &mut Option<ModAct>) {
        if can_undo && ui.add(theme::button(theme::Kind::Regular, "Undo last drag")).clicked() {
            *act = Some(ModAct::Undo);
            ui.close();
        }
        if separator {
            if ui.add(theme::button(theme::Kind::Regular, "Separator above")).on_hover_text("Puts a named separator above this row.").clicked() {
                *act = Some(ModAct::Separator(index, true));
                ui.close();
            }
            if ui.add(theme::button(theme::Kind::Regular, "Separator below")).on_hover_text("Puts a named separator below this row.").clicked() {
                *act = Some(ModAct::Separator(index, false));
                ui.close();
            }
            if ui.add(theme::button(theme::Kind::Regular, "Make mod below")).on_hover_text("Turns loose files in Overwrite into a mod under this row. The game folder is not used.").clicked() {
                *act = Some(ModAct::MakeBelow(index));
                ui.close();
            }
            if ui.add(theme::button(theme::Kind::Regular, if folded { "Expand separator" } else { "Collapse separator" })).on_hover_text("Or click the arrow on the row.").clicked() {
                *act = Some(ModAct::Fold(index));
                ui.close();
            }
            Self::fold_all_items(ui, fold_all, act);
            if ui.add(theme::button(theme::Kind::Regular, "Colour…")).on_hover_text("This separator's own colour. Default is the page's gold.").clicked() {
                *act = Some(ModAct::Colour(index));
                ui.close();
            }
            if ui.add(theme::button(theme::Kind::Regular, "Rename…")).on_hover_text("Or double-click the separator.").clicked() {
                *act = Some(ModAct::RenameSeparator(index));
                ui.close();
            }
            if ui.add(theme::button(theme::Kind::Regular, "Remove…")).clicked() {
                *act = Some(ModAct::Recycle(index));
                ui.close();
            }
            return;
        }
        if ui.add(theme::button(theme::Kind::Regular, "Enable selected")).clicked() {
            *act = Some(ModAct::SetSelected(true));
            ui.close();
        }
        if ui.add(theme::button(theme::Kind::Regular, "Disable selected")).clicked() {
            *act = Some(ModAct::SetSelected(false));
            ui.close();
        }
        if ui.add(theme::button(theme::Kind::Regular, if filtering { "Show all plugins" } else { "Show only its plugins" })).on_hover_text("Limits the Plugins tab to the plugins in this mod's folder.").clicked() {
            *act = Some(ModAct::FilterPlugins(index));
            ui.close();
        }
        if ui.add(theme::button(theme::Kind::Regular, "Rename mod…")).clicked() {
            *act = Some(ModAct::Rename(index));
            ui.close();
        }
        if ui.add(theme::button(theme::Kind::Regular, "Remove mod…")).clicked() {
            *act = Some(ModAct::Recycle(index));
            ui.close();
        }
        if ui.add(theme::button(theme::Kind::Regular, "Create backup")).on_hover_text("A dated copy of the mod list and the load order. The mod files stay.").clicked() {
            *act = Some(ModAct::Backup);
            ui.close();
        }
        if ui.add(theme::button(theme::Kind::Regular, "Open in Explorer")).clicked() {
            *act = Some(ModAct::Open(index));
            ui.close();
        }
        ui.separator();
        if ui.add_enabled(index > 0, theme::button(theme::Kind::Regular, "Move to top")).clicked() {
            *act = Some(ModAct::Top(index));
            ui.close();
        }
        if ui.add_enabled(index + 1 < count, theme::button(theme::Kind::Regular, "Move to bottom")).clicked() {
            *act = Some(ModAct::Bottom(index));
            ui.close();
        }
        if ui.add(theme::button(theme::Kind::Regular, "Show conflicts")).clicked() {
            *act = Some(ModAct::Overwrites);
            ui.close();
        }
        if ui.add(theme::button(theme::Kind::Regular, "Check scripts")).on_hover_text("Runs `fnvtool ext connections` on this mod (or all selected mods) and merges results into the Compat cache.").clicked() {
            *act = Some(ModAct::CheckScripts(index));
            ui.close();
        }
        if ui.add_enabled(shared, theme::button(theme::Kind::Regular, "Copy conflict paths")).clicked() {
            ui.ctx().copy_text(paths.to_string());
            *act = Some(ModAct::Copied(paths.lines().count()));
            ui.close();
        }
        if ui.add(theme::button(theme::Kind::Regular, if locked { "Unlock" } else { "Lock" })).on_hover_text("A locked row stays where it is when another row is dragged.").clicked() {
            *act = Some(ModAct::Lock(index));
            ui.close();
        }
        if ui.add(theme::button(theme::Kind::Regular, "Note…")).clicked() {
            *act = Some(ModAct::Note(index));
            ui.close();
        }
        if ui.add(theme::button(theme::Kind::Regular, "Tags…")).on_hover_text("This mod's own labels. They are kept by the launcher, in one file for every profile.").clicked() {
            *act = Some(ModAct::Tags(index));
            ui.close();
        }
        if ui.add(theme::button(theme::Kind::Regular, "Make mod below")).on_hover_text("Turns loose files in Overwrite into a mod under this row. The game folder is not used.").clicked() {
            *act = Some(ModAct::MakeBelow(index));
            ui.close();
        }
        if ui.add(theme::button(theme::Kind::Regular, "Separator above")).on_hover_text("A named line in the mod list. Not a mod.").clicked() {
            *act = Some(ModAct::Separator(index, true));
            ui.close();
        }
        if ui.add(theme::button(theme::Kind::Regular, "Separator below")).on_hover_text("A named line in the mod list. Not a mod.").clicked() {
            *act = Some(ModAct::Separator(index, false));
            ui.close();
        }
        ui.separator();
        Self::fold_all_items(ui, fold_all, act);
    }

    /// The menu's "Collapse all separators" and "Expand all separators". `can` says whether
    /// any separator is open (collapse) and whether any is collapsed (expand); an item that
    /// would change nothing is greyed. Both act on the whole list, filtered-out rows too.
    pub(in crate::app) fn fold_all_items(ui: &mut egui::Ui, can: (bool, bool), act: &mut Option<ModAct>) {
        if ui.add_enabled(can.0, theme::button(theme::Kind::Regular, "Collapse all separators")).on_hover_text("Every separator in the list, also the ones a filter hides.").clicked() {
            *act = Some(ModAct::FoldAll(true));
            ui.close();
        }
        if ui.add_enabled(can.1, theme::button(theme::Kind::Regular, "Expand all separators")).on_hover_text("Every separator in the list, also the ones a filter hides.").clicked() {
            *act = Some(ModAct::FoldAll(false));
            ui.close();
        }
    }

    pub(in crate::app) fn apply_mod_act(&mut self, act: ModAct) {
        match act {
            ModAct::Open(index) => self.open_mod_folder(index),
            ModAct::FilterPlugins(index) => {
                if let Some(name) = self.mod_rows.get(index).map(|r| r.name.clone()) {
                    self.plugin_only_folder = if self.plugin_only_folder.as_deref() == Some(name.as_str()) { None } else { Some(name) };
                }
            }
            ModAct::Top(index) => self.move_mod_row(index, 0),
            ModAct::Bottom(index) => {
                let last = self.mod_rows.len().saturating_sub(1);
                self.move_mod_row(index, last);
            }
            ModAct::Overwrites => {
                self.right_tab = TAB_CONFLICTS;
                self.conflicts_selected_only = true;
            }
            ModAct::Copied(n) => self.message = Some((format!("Copied {n} conflict paths."), false)),
            ModAct::Rename(index) => {
                if let Some(name) = self.mod_rows.get(index).map(|r| r.name.clone()) {
                    self.mod_rename_text = name;
                    self.mod_rename = Some(index);
                    self.mod_recycle = None;
                }
            }
            ModAct::Recycle(index) => {
                self.mod_recycle = Some(index);
                self.mod_rename = None;
            }
            ModAct::Lock(index) => {
                if let Some(row) = self.mod_rows.get_mut(index) {
                    if !row.separator {
                        row.locked = !row.locked;
                        self.mods_dirty = true;
                    }
                }
            }
            ModAct::Note(index) => {
                if let Some(name) = self.mod_rows.get(index).filter(|r| !r.separator).map(|r| r.name.clone()) {
                    self.mod_note = self.mod_note_path(&name).and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
                    self.mod_note_for = Some(name);
                }
            }
            ModAct::Separator(index, above) => {
                self.separator_edit = None;
                self.separator_at = Some(index);
                self.separator_above = above;
                self.separator_name.clear();
                self.separator_focus = true;
            }
            ModAct::RenameSeparator(index) => {
                if let Some(name) = self.mod_rows.get(index).filter(|r| r.separator).map(|r| r.name.clone()) {
                    self.separator_at = None;
                    self.separator_edit = Some(index);
                    self.separator_name = name;
                    self.separator_focus = true;
                }
            }
            ModAct::MakeBelow(index) => self.make_mod_below(index),
            ModAct::Tags(index) => {
                if let Some(name) = self.mod_rows.get(index).filter(|r| !r.separator).map(|r| r.name.clone()) {
                    self.tags_edit = self.mod_tags.get(&name.to_ascii_lowercase()).map(|tags| tags.join(", ")).unwrap_or_default();
                    let files = self.folder_files.get(&name).cloned().unwrap_or_default();
                    let roots = self.home.as_ref().map(|home| top_level_names(&home.mods().join(&name))).unwrap_or_default();
                    let kind = self.folder_types.get(&name).copied().unwrap_or("");
                    self.tags_suggested = suggested_tags(kind, &files, &roots);
                    self.tags_for = Some(name);
                    self.mod_note_for = None;
                    self.mod_rename = None;
                    self.mod_recycle = None;
                }
            }
            ModAct::Fold(index) => {
                if let Some(row) = self.mod_rows.get_mut(index).filter(|r| r.separator) {
                    row.collapsed = !row.collapsed;
                    self.mods_dirty = true;
                }
            }
            ModAct::FoldAll(collapsed) => {
                if fold_all(&mut self.mod_rows, collapsed) {
                    self.mods_dirty = true;
                }
            }
            ModAct::Colour(index) => {
                if let Some(row) = self.mod_rows.get(index).filter(|r| r.separator) {
                    let [red, green, blue, _] = row.colour.map(|[r, g, b]| [r, g, b, 0xFF]).unwrap_or_else(|| theme::p().separator.to_srgba_unmultiplied());
                    self.sep_colour_edit = [red, green, blue];
                    self.sep_colour_for = Some(row.name.clone());
                }
            }
            ModAct::Undo => self.undo_last_drag(),
            ModAct::SetSelected(on) => self.set_selected_mods(on),
            ModAct::Backup => self.save_dated_backup(),
            ModAct::CheckScripts(_) => {}
        }
    }

    pub(in crate::app) fn move_mod_row(&mut self, from: usize, to: usize) {
        if from >= self.mod_rows.len() || to >= self.mod_rows.len() {
            return;
        }
        let prior = self.mod_rows.clone();
        let next = reorder_mods(&prior, from, to);
        if next.iter().map(|r| &r.name).eq(prior.iter().map(|r| &r.name)) {
            return;
        }
        self.drag_undo = Some(prior);
        self.mod_rows = next;
        self.mod_drag = None;
        self.bump_mod_mutation();
        self.mods_dirty = true;
        self.recompute_clashes();
        self.recompute_compat();
    }

    pub(in crate::app) fn open_mod_folder(&mut self, index: usize) {
        let Some(name) = self.mod_rows.get(index).map(|r| r.name.clone()) else { return };
        let Some(home) = &self.home else { return };
        if Self::one_name(&name).is_err() {
            self.message = Some(("That folder was not opened.".into(), true));
            return;
        }
        let dir = home.mods().join(&name);
        if dir.is_dir() {
            launch::open_folder(&dir);
        } else {
            self.message = Some((format!("{name} is not in the mods folder."), true));
        }
    }

    pub(in crate::app) fn mod_rename_line(&mut self, ui: &mut egui::Ui) {
        let Some(index) = self.mod_rename else { return };
        let Some(current) = self.mod_rows.get(index).map(|r| r.name.clone()) else {
            self.mod_rename = None;
            return;
        };
        ui.horizontal(|ui| {
            ui.add(theme::text_line(&mut self.mod_rename_text).hint_text(&current).desired_width(ui.available_width() - 150.0));
            if ui.add(theme::button(theme::Kind::Regular, "Rename")).clicked() {
                self.rename_mod_at(index);
            }
            if ui.add(theme::button(theme::Kind::Regular, "Cancel")).clicked() {
                self.mod_rename = None;
            }
        });
    }

    /// The colour picker for a separator, open from its Colour… menu item. A change takes
    /// effect on the row at once and is saved with the list.
    pub(in crate::app) fn sep_colour_line(&mut self, ui: &mut egui::Ui) {
        let Some(name) = self.sep_colour_for.clone() else { return };
        let Some(index) = self.mod_rows.iter().position(|r| r.separator && r.name.eq_ignore_ascii_case(&name)) else {
            self.sep_colour_for = None;
            return;
        };
        let mut default = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Colour for {name}")).small().color(theme::p().weak));
            if ui.color_edit_button_srgb(&mut self.sep_colour_edit).changed() {
                self.mod_rows[index].colour = Some(self.sep_colour_edit);
                self.mods_dirty = true;
            }
            default = ui.add(theme::button(theme::Kind::Regular, "Default colour")).on_hover_text("Back to the page's gold.").clicked();
            if ui.add(theme::button(theme::Kind::Regular, "Close")).clicked() {
                self.sep_colour_for = None;
            }
        });
        if default {
            self.mod_rows[index].colour = None;
            let [red, green, blue, _] = theme::p().separator.to_srgba_unmultiplied();
            self.sep_colour_edit = [red, green, blue];
            self.mods_dirty = true;
        }
    }

    pub(in crate::app) fn mod_recycle_line(&mut self, ui: &mut egui::Ui) {
        let Some(index) = self.mod_recycle else { return };
        let Some(name) = self.mod_rows.get(index).map(|r| r.name.clone()) else {
            self.mod_recycle = None;
            return;
        };
        ui.horizontal(|ui| {
            let many = self.mod_selected.len() > 1 && self.mod_selected.contains(&name);
            if many {
                ui.label(RichText::new(format!("Move {} selected mods to {BIN}?", self.mod_selected.len())).small().color(theme::p().bad));
                if ui.add(theme::button(theme::Kind::Regular, "Move")).clicked() {
                    self.remove_selected_mods();
                }
            } else {
                let gone = self.mod_missing.contains(&name.to_ascii_lowercase());
                let question = if gone { format!("Remove {name} from the list?") } else { format!("Move {name} to {BIN}?") };
                ui.label(RichText::new(question).small().color(theme::p().bad));
                if ui.add(theme::button(theme::Kind::Regular, if gone { "Remove" } else { "Move" })).clicked() {
                    self.recycle_mod_at(index);
                }
            }
            if ui.add(theme::button(theme::Kind::Regular, "Cancel")).clicked() {
                self.mod_recycle = None;
            }
        });
    }


    pub(in crate::app) fn commit_separator(&mut self) {
        let name = self.separator_name.trim();
        if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains('%') {
            self.message = Some(("Type a separator name. No slash.".into(), true));
            return;
        }
        let name = name.to_string();
        if let Some(index) = self.separator_edit {
            if self.mod_rows.get(index).is_some_and(|r| r.separator) {
                self.mod_rows[index].name = name;
                self.mods_dirty = true;
            }
            self.separator_edit = None;
            self.separator_name.clear();
            return;
        }
        let Some(after) = self.separator_at else { return };
        let at = if self.separator_above { after } else { after.saturating_add(1) };
        let at = at.min(self.mod_rows.len());
        self.mod_rows.insert(at, ModRow { name, on: false, separator: true, locked: false, colour: None, collapsed: false });
        self.mods_dirty = true;
        self.separator_at = None;
        self.separator_name.clear();
    }

    pub(in crate::app) fn undo_last_drag(&mut self) {
        if let Some(rows) = self.drag_undo.take() {
            self.mod_rows = rows;
            self.bump_mod_mutation();
            self.mods_dirty = true;
            self.recompute_clashes();
            self.recompute_compat();
        }
    }

    /// Turns the selected mods on or off, in the list's order, so the same selection always
    /// ends the same way (#4589).
    pub(in crate::app) fn set_selected_mods(&mut self, on: bool) {
        let indexes: Vec<usize> = self.mod_rows.iter().enumerate().filter(|(_, r)| !r.separator && self.mod_selected.contains(&r.name)).map(|(i, _)| i).collect();
        if !on {
            self.disable_mod_rows(&indexes);
            return;
        }
        for index in indexes {
            self.set_mod_on(index, true);
        }
    }

    pub(in crate::app) fn remove_selected_mods(&mut self) {
        let names = self.mod_selected.selected.clone();
        let indexes: Vec<usize> = self.mod_rows.iter().enumerate().filter(|(_, r)| names.contains(&r.name)).map(|(i, _)| i).collect();
        for index in indexes.into_iter().rev() {
            self.recycle_mod_at(index);
        }
        self.bump_mod_mutation();
        self.mod_selected.clear();
        self.mod_recycle = None;
    }


}

/// Returns `(owned, to_untick)` lowercase plugin names for a scanned mod `folder`.
/// `owned` starts from `row_plugins` (falling back to `plugin_home` only for a missing mod),
/// and `to_untick` drops plugins still provided by `Data`, `overwrite/`, loose top-level files,
/// or another enabled mod row.
#[allow(clippy::too_many_arguments)]
fn untick_plugin_keys_scanned(
    folder: &str,
    row_plugins: &HashMap<String, Vec<String>>,
    mod_missing: &HashSet<String>,
    plugin_home: &HashMap<String, String>,
    rows: &[ModRow],
    overwrite_plugins: &HashMap<String, PathBuf>,
    loose_plugins: &HashSet<String>,
    game: Option<&GameInstall>,
) -> (HashSet<String>, HashSet<String>) {
    let owned: HashSet<String> = if let Some(list) = row_plugins.get(folder) {
        list.iter().cloned().collect()
    } else if mod_missing.contains(&folder.to_ascii_lowercase()) {
        plugin_home
            .iter()
            .filter(|(_, owner)| *owner == folder)
            .map(|(key, _)| key.clone())
            .collect()
    } else {
        HashSet::new()
    };
    let mut to_untick = owned.clone();
    to_untick.retain(|key| {
        !game.is_some_and(|g| g.data_file(key).is_some())
            && !overwrite_plugins.contains_key(key)
            && !loose_plugins.contains(key)
            && !rows.iter().any(|r| {
                r.on
                    && !r.separator
                    && !r.name.eq_ignore_ascii_case(folder)
                    && row_plugins.get(&r.name).is_some_and(|ps| ps.iter().any(|p| p == key))
            })
    });
    (owned, to_untick)
}

/// Reads `overwrite/`, loose top-level files in `mods/`, and every enabled non-separator
/// mod folder once, returning all lowercase plugin names still served on disk.
fn collect_active_disk_providers(
    home: &EngineHome,
    rows: &[ModRow],
    mut on_mod_visit: impl FnMut(&str),
) -> HashSet<String> {
    let mut providers = HashSet::new();
    for (name, _) in plugins::plugins_in_tree(&home.overwrite()) {
        providers.insert(name.to_ascii_lowercase());
    }
    let mods_dir = home.mods();
    if let Ok(entries) = std::fs::read_dir(&mods_dir) {
        for entry in entries.flatten() {
            if entry.path().is_file() {
                if let Some(name) = entry.file_name().to_str() {
                    providers.insert(name.to_ascii_lowercase());
                }
            }
        }
    }
    for row in rows {
        if !row.on || row.separator {
            continue;
        }
        on_mod_visit(&row.name);
        let mod_dir = fnv_install::child_ci(&mods_dir, &row.name).unwrap_or_else(|| mods_dir.join(&row.name));
        for (name, _) in plugins::plugins_in_tree(&mod_dir) {
            providers.insert(name.to_ascii_lowercase());
        }
    }
    providers
}

/// Returns `(owned, to_untick)` lowercase plugin names for a batch of unscanned `folders`
/// whose rows have already been switched off in `rows`, walking remaining enabled mods and
/// `overwrite/` at most once for the whole batch.
fn untick_batch_keys_from_disk_with(
    home: &EngineHome,
    game: Option<&GameInstall>,
    rows: &[ModRow],
    folders: &[&str],
    on_mod_visit: impl FnMut(&str),
) -> Vec<(HashSet<String>, HashSet<String>)> {
    let mods_dir = home.mods();
    let owned_per_folder: Vec<HashSet<String>> = folders
        .iter()
        .map(|folder| {
            let mod_dir = fnv_install::child_ci(&mods_dir, folder).unwrap_or_else(|| mods_dir.join(folder));
            plugins::plugins_in_tree(&mod_dir)
                .into_iter()
                .map(|(n, _)| n.to_ascii_lowercase())
                .collect()
        })
        .collect();
    if owned_per_folder.iter().all(HashSet::is_empty) {
        return vec![(HashSet::new(), HashSet::new()); folders.len()];
    }
    let active_providers = collect_active_disk_providers(home, rows, on_mod_visit);
    owned_per_folder
        .into_iter()
        .map(|owned| {
            let mut to_untick = owned.clone();
            to_untick.retain(|name| {
                !active_providers.contains(name)
                    && !game.is_some_and(|g| g.data_file(name).is_some())
            });
            (owned, to_untick)
        })
        .collect()
}

/// Finds the lowercase plugin names owned by `folder` that should be unticked when
/// the folder is turned off before the first full scan has populated `plugin_home`.
/// Plugins still provided by the game `Data` folder, a loose file at the top of
/// `mods/`, `overwrite/`, or another enabled mod row are left out.
#[cfg(test)]
pub(in crate::app) fn untick_plugin_keys_from_disk(
    home: &EngineHome,
    game: Option<&GameInstall>,
    rows: &[ModRow],
    folder: &str,
) -> HashSet<String> {
    untick_batch_keys_from_disk_with(home, game, rows, &[folder], |_| {})
        .into_iter()
        .next()
        .map(|(_, to_untick)| to_untick)
        .unwrap_or_default()
}

/// Remembers every currently-active owned plugin of each target (including plugins kept
/// active by another mod, `overwrite/`, loose files, or another mod in the same batch)
/// before unticking the union of `to_untick` sets (never touching `FalloutNV.esm`).
fn apply_batch_disable_to_plugin_list(
    list: &mut plugins::PluginList,
    targets: &[(String, HashSet<String>, HashSet<String>)],
) -> Vec<(String, HashSet<String>)> {
    let remembered: Vec<(String, HashSet<String>)> = targets
        .iter()
        .map(|(folder, owned, _)| {
            let kept: HashSet<String> = list
                .entries
                .iter()
                .filter(|entry| {
                    entry.active
                        && !entry.name.eq_ignore_ascii_case("FalloutNV.esm")
                        && owned.contains(&entry.name.to_ascii_lowercase())
                })
                .map(|entry| entry.name.clone())
                .collect();
            (folder.clone(), kept)
        })
        .collect();
    let mut untick_union = HashSet::new();
    for (_, _, to_untick) in targets {
        untick_union.extend(to_untick.iter().map(String::as_str));
    }
    for entry in &mut list.entries {
        if entry.name.eq_ignore_ascii_case("FalloutNV.esm") {
            continue;
        }
        let key = entry.name.to_ascii_lowercase();
        if untick_union.contains(key.as_str()) {
            entry.active = false;
        }
    }
    remembered
}

/// Adds a mod's plugins (unless missing) and re-enables remembered plugins (or all of
/// them when nothing was remembered), never turning off a plugin that is already active.
fn apply_tick_to_plugin_list(
    list: &mut plugins::PluginList,
    names: &[String],
    gone: bool,
    remembered: Option<&HashSet<String>>,
) {
    if !gone {
        list.add_new(names);
    }
    for entry in &mut list.entries {
        let key = entry.name.to_ascii_lowercase();
        if !names.iter().any(|n| n.eq_ignore_ascii_case(&key)) {
            continue;
        }
        let restore = remembered.as_ref().is_none_or(|set| {
            set.is_empty() || set.iter().any(|n| n.eq_ignore_ascii_case(&entry.name))
        });
        if restore {
            entry.active = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untick_before_first_scan_reads_disk_and_respects_other_providers() {
        let root = std::env::temp_dir().join(format!(
            "nvf-untick-prescan-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let home = EngineHome::new(root.join("home"));
        let mods = home.mods();
        let data = root.join("game").join("Data");
        let overwrite = home.overwrite();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&overwrite).unwrap();
        std::fs::write(data.join("FalloutNV.esm"), b"esm").unwrap();
        std::fs::write(data.join("InData.esp"), b"esp").unwrap();
        let game = GameInstall::open(&data).unwrap();

        let target = mods.join("TargetMod");
        std::fs::create_dir_all(&target).unwrap();
        for p in [
            "Unique.esp",
            "SharedOn.esp",
            "SharedOff.esp",
            "InOverwrite.esp",
            "LooseTop.esp",
            "InData.esp",
            "FalloutNV.esm",
        ] {
            std::fs::write(target.join(p), b"esp").unwrap();
        }
        let other_on = mods.join("OtherOnMod");
        std::fs::create_dir_all(&other_on).unwrap();
        std::fs::write(other_on.join("SharedOn.esp"), b"esp").unwrap();
        let other_off = mods.join("OtherOffMod");
        std::fs::create_dir_all(&other_off).unwrap();
        std::fs::write(other_off.join("SharedOff.esp"), b"esp").unwrap();
        std::fs::write(mods.join("LooseTop.esp"), b"esp").unwrap();
        std::fs::write(overwrite.join("InOverwrite.esp"), b"esp").unwrap();

        let row = |name: &str, on: bool| ModRow {
            name: name.into(),
            on,
            separator: false,
            locked: false,
            colour: None,
            collapsed: false,
        };
        let rows = vec![
            row("TargetMod", false),
            row("OtherOnMod", true),
            row("OtherOffMod", false),
        ];
        // No scan has run (plugin_home / row_plugins are empty): disk fallback handles
        // Cancel, Play, and deferred-scan completion alike.
        let keys = untick_plugin_keys_from_disk(&home, Some(&game), &rows, "TargetMod");
        assert_eq!(
            keys,
            HashSet::from(["unique.esp".to_string(), "sharedoff.esp".to_string()])
        );

        let mut list = plugins::PluginList {
            entries: [
                "FalloutNV.esm",
                "InData.esp",
                "LooseTop.esp",
                "InOverwrite.esp",
                "SharedOn.esp",
                "SharedOff.esp",
                "Unique.esp",
            ]
            .into_iter()
            .map(|n| plugins::PluginEntry {
                name: n.into(),
                active: true,
            })
            .collect(),
        };
        let remembered = apply_batch_disable_to_plugin_list(
            &mut list,
            &[("TargetMod".to_string(), keys.clone(), keys)],
        )
        .into_iter()
        .next()
        .unwrap()
        .1;
        assert_eq!(
            remembered,
            HashSet::from(["Unique.esp".to_string(), "SharedOff.esp".to_string()])
        );
        let text = list.to_text();
        assert!(text.contains("*FalloutNV.esm"), "{text}");
        assert!(text.contains("*InData.esp"), "{text}");
        assert!(text.contains("*LooseTop.esp"), "{text}");
        assert!(text.contains("*InOverwrite.esp"), "{text}");
        assert!(text.contains("*SharedOn.esp"), "{text}");
        assert!(!text.contains("*SharedOff.esp"), "{text}");
        assert!(!text.contains("*Unique.esp"), "{text}");

        // Without GameInstall, FalloutNV.esm is still protected by apply_batch_disable_to_plugin_list.
        let no_game_keys = untick_plugin_keys_from_disk(&home, None, &rows, "TargetMod");
        assert!(no_game_keys.contains("falloutnv.esm"));
        let mut base = plugins::PluginList {
            entries: vec![plugins::PluginEntry {
                name: "FalloutNV.esm".into(),
                active: true,
            }],
        };
        let base_rem = apply_batch_disable_to_plugin_list(
            &mut base,
            &[("TargetMod".to_string(), no_game_keys.clone(), no_game_keys)],
        )
        .into_iter()
        .next()
        .unwrap()
        .1;
        assert!(base_rem.is_empty());
        assert!(base.entries[0].active);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn shared_plugin_unticks_when_both_owning_mods_turn_off_in_either_order() {
        let row = |name: &str, on: bool| ModRow {
            name: name.into(),
            on,
            separator: false,
            locked: false,
            colour: None,
            collapsed: false,
        };
        let row_plugins = HashMap::from([
            ("A".to_string(), vec!["shared.esp".to_string()]),
            ("B".to_string(), vec!["shared.esp".to_string()]),
        ]);
        // `plugin_home` names only the lowest row (`B`).
        let plugin_home = HashMap::from([
            ("shared.esp".to_string(), "B".to_string()),
            ("missing.esp".to_string(), "Gone".to_string()),
        ]);
        let mod_missing = HashSet::from(["gone".to_string()]);
        let empty_overwrite = HashMap::new();
        let empty_loose = HashSet::new();

        // Turn off B (lower) first: Shared.esp stays on because A is still on.
        let mut rows = vec![row("A", true), row("B", true)];
        let mut list = plugins::PluginList {
            entries: vec![plugins::PluginEntry {
                name: "Shared.esp".into(),
                active: true,
            }],
        };
        rows[1].on = false;
        let (owned_b, untick_b) = untick_plugin_keys_scanned("B", &row_plugins, &mod_missing, &plugin_home, &rows, &empty_overwrite, &empty_loose, None);
        apply_batch_disable_to_plugin_list(&mut list, &[("B".to_string(), owned_b, untick_b)]);
        assert!(list.entries[0].active, "Shared.esp must stay on while A is still on");

        // Turn off A (upper) next: Shared.esp must now untick even though plugin_home names B.
        rows[0].on = false;
        let (owned_a, untick_a) = untick_plugin_keys_scanned("A", &row_plugins, &mod_missing, &plugin_home, &rows, &empty_overwrite, &empty_loose, None);
        apply_batch_disable_to_plugin_list(&mut list, &[("A".to_string(), owned_a, untick_a)]);
        assert!(!list.entries[0].active, "Shared.esp must untick once both A and B are off");

        // Reverse order (A then B) also leaves Shared.esp on after A and unticks it after B.
        let mut rows2 = vec![row("A", true), row("B", true)];
        let mut list2 = plugins::PluginList {
            entries: vec![plugins::PluginEntry {
                name: "Shared.esp".into(),
                active: true,
            }],
        };
        rows2[0].on = false;
        let (owned_a2, untick_a2) = untick_plugin_keys_scanned("A", &row_plugins, &mod_missing, &plugin_home, &rows2, &empty_overwrite, &empty_loose, None);
        apply_batch_disable_to_plugin_list(&mut list2, &[("A".to_string(), owned_a2, untick_a2)]);
        assert!(list2.entries[0].active, "Shared.esp must stay on while B is still on");
        rows2[1].on = false;
        let (owned_b2, untick_b2) = untick_plugin_keys_scanned("B", &row_plugins, &mod_missing, &plugin_home, &rows2, &empty_overwrite, &empty_loose, None);
        apply_batch_disable_to_plugin_list(&mut list2, &[("B".to_string(), owned_b2, untick_b2)]);
        assert!(!list2.entries[0].active, "Shared.esp must untick once both A and B are off");

        // Missing mod absent from row_plugins still falls back to plugin_home.
        let gone_rows = vec![row("Gone", false)];
        let (_, gone_keys) = untick_plugin_keys_scanned("Gone", &row_plugins, &mod_missing, &plugin_home, &gone_rows, &empty_overwrite, &empty_loose, None);
        assert_eq!(gone_keys, HashSet::from(["missing.esp".to_string()]));
    }

    #[test]
    fn shared_plugin_stays_on_when_b_toggles_off_and_on_with_a_still_on() {
        let root = std::env::temp_dir().join(format!(
            "nvf-untick-shared-single-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let home = EngineHome::new(root.join("home"));
        let mods = home.mods();
        std::fs::create_dir_all(mods.join("A")).unwrap();
        std::fs::write(mods.join("A").join("X.esp"), b"esp").unwrap();
        std::fs::create_dir_all(mods.join("B")).unwrap();
        for p in ["X.esp", "Y.esp", "Z.esp"] {
            std::fs::write(mods.join("B").join(p), b"esp").unwrap();
        }
        let row = |name: &str, on: bool| ModRow {
            name: name.into(),
            on,
            separator: false,
            locked: false,
            colour: None,
            collapsed: false,
        };
        let b_names = vec!["X.esp".to_string(), "Y.esp".to_string(), "Z.esp".to_string()];
        let is_active = |list: &plugins::PluginList, name: &str| {
            list.entries.iter().find(|e| e.name == name).unwrap().active
        };
        let mk_list = || plugins::PluginList {
            entries: [
                ("X.esp", true),
                ("Y.esp", true),
                ("Z.esp", false),
            ]
            .into_iter()
            .map(|(n, active)| plugins::PluginEntry { name: n.into(), active })
            .collect(),
        };

        // 1. Scanned path: B off then on while A stays on.
        let row_plugins = HashMap::from([
            ("A".to_string(), vec!["x.esp".to_string()]),
            ("B".to_string(), vec!["x.esp".to_string(), "y.esp".to_string(), "z.esp".to_string()]),
        ]);
        let plugin_home = HashMap::from([
            ("x.esp".to_string(), "B".to_string()),
            ("y.esp".to_string(), "B".to_string()),
            ("z.esp".to_string(), "B".to_string()),
        ]);
        let rows = vec![row("A", true), row("B", false)];
        let (owned_s, untick_s) = untick_plugin_keys_scanned("B", &row_plugins, &HashSet::new(), &plugin_home, &rows, &HashMap::new(), &HashSet::new(), None);
        let mut list_s = mk_list();
        let rem_s = apply_batch_disable_to_plugin_list(&mut list_s, &[("B".to_string(), owned_s, untick_s)])
            .into_iter()
            .next()
            .unwrap()
            .1;
        assert!(is_active(&list_s, "X.esp"));
        assert!(!is_active(&list_s, "Y.esp"));
        assert!(!is_active(&list_s, "Z.esp"));
        assert_eq!(rem_s, HashSet::from(["X.esp".to_string(), "Y.esp".to_string()]));
        apply_tick_to_plugin_list(&mut list_s, &b_names, false, Some(&rem_s));
        assert!(is_active(&list_s, "X.esp"));
        assert!(is_active(&list_s, "Y.esp"));
        assert!(!is_active(&list_s, "Z.esp"));

        // 2. Pre-scan disk path: B off then on while A stays on.
        let (owned_d, untick_d) = untick_batch_keys_from_disk_with(&home, None, &rows, &["B"], |_| {})
            .into_iter()
            .next()
            .unwrap();
        let mut list_d = mk_list();
        let rem_d = apply_batch_disable_to_plugin_list(&mut list_d, &[("B".to_string(), owned_d, untick_d)])
            .into_iter()
            .next()
            .unwrap()
            .1;
        assert!(is_active(&list_d, "X.esp"));
        assert!(!is_active(&list_d, "Y.esp"));
        assert!(!is_active(&list_d, "Z.esp"));
        assert_eq!(rem_d, HashSet::from(["X.esp".to_string(), "Y.esp".to_string()]));
        apply_tick_to_plugin_list(&mut list_d, &b_names, false, Some(&rem_d));
        assert!(is_active(&list_d, "X.esp"));
        assert!(is_active(&list_d, "Y.esp"));
        assert!(!is_active(&list_d, "Z.esp"));

        // 3. Shared with overwrite/ (no mod A): B off then on keeps X.esp and restores Y.esp.
        std::fs::create_dir_all(home.overwrite()).unwrap();
        std::fs::write(home.overwrite().join("X.esp"), b"esp").unwrap();
        let rows_ovr = vec![row("B", false)];
        let (owned_o, untick_o) = untick_batch_keys_from_disk_with(&home, None, &rows_ovr, &["B"], |_| {})
            .into_iter()
            .next()
            .unwrap();
        let mut list_o = mk_list();
        let rem_o = apply_batch_disable_to_plugin_list(&mut list_o, &[("B".to_string(), owned_o, untick_o)])
            .into_iter()
            .next()
            .unwrap()
            .1;
        assert!(is_active(&list_o, "X.esp"));
        assert!(!is_active(&list_o, "Y.esp"));
        assert!(!is_active(&list_o, "Z.esp"));
        assert_eq!(rem_o, HashSet::from(["X.esp".to_string(), "Y.esp".to_string()]));
        apply_tick_to_plugin_list(&mut list_o, &b_names, false, Some(&rem_o));
        assert!(is_active(&list_o, "X.esp"));
        assert!(is_active(&list_o, "Y.esp"));
        assert!(!is_active(&list_o, "Z.esp"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn shared_plugin_restores_when_a_and_b_toggle_off_and_on_together() {
        let root = std::env::temp_dir().join(format!(
            "nvf-untick-shared-bulk-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let home = EngineHome::new(root.join("home"));
        let mods = home.mods();
        std::fs::create_dir_all(mods.join("A")).unwrap();
        std::fs::write(mods.join("A").join("X.esp"), b"esp").unwrap();
        std::fs::create_dir_all(mods.join("B")).unwrap();
        std::fs::write(mods.join("B").join("X.esp"), b"esp").unwrap();
        std::fs::write(mods.join("B").join("Y.esp"), b"esp").unwrap();
        let row = |name: &str, on: bool| ModRow {
            name: name.into(),
            on,
            separator: false,
            locked: false,
            colour: None,
            collapsed: false,
        };
        let a_names = vec!["X.esp".to_string()];
        let b_names = vec!["X.esp".to_string(), "Y.esp".to_string()];
        let is_active = |list: &plugins::PluginList, name: &str| {
            list.entries.iter().find(|e| e.name == name).unwrap().active
        };
        let mk_list = || plugins::PluginList {
            entries: vec![
                plugins::PluginEntry { name: "X.esp".into(), active: true },
                plugins::PluginEntry { name: "Y.esp".into(), active: true },
            ],
        };
        let rows = vec![row("A", false), row("B", false)];

        // Scanned path.
        let row_plugins = HashMap::from([
            ("A".to_string(), vec!["x.esp".to_string()]),
            ("B".to_string(), vec!["x.esp".to_string(), "y.esp".to_string()]),
        ]);
        let (oa, ua) = untick_plugin_keys_scanned("A", &row_plugins, &HashSet::new(), &HashMap::new(), &rows, &HashMap::new(), &HashSet::new(), None);
        let (ob, ub) = untick_plugin_keys_scanned("B", &row_plugins, &HashSet::new(), &HashMap::new(), &rows, &HashMap::new(), &HashSet::new(), None);
        let scanned_targets = vec![
            ("A".to_string(), oa, ua),
            ("B".to_string(), ob, ub),
        ];

        // Pre-scan disk path.
        let disk_pairs = untick_batch_keys_from_disk_with(&home, None, &rows, &["A", "B"], |_| {});
        let disk_targets = vec![
            ("A".to_string(), disk_pairs[0].0.clone(), disk_pairs[0].1.clone()),
            ("B".to_string(), disk_pairs[1].0.clone(), disk_pairs[1].1.clone()),
        ];

        for (label, targets) in [("scanned", scanned_targets), ("disk", disk_targets)] {
            let mut list = mk_list();
            let remembered: HashMap<String, HashSet<String>> =
                apply_batch_disable_to_plugin_list(&mut list, &targets).into_iter().collect();
            assert!(!is_active(&list, "X.esp"), "{label}");
            assert!(!is_active(&list, "Y.esp"), "{label}");
            assert_eq!(remembered.get("A"), Some(&HashSet::from(["X.esp".to_string()])), "{label}");
            assert_eq!(remembered.get("B"), Some(&HashSet::from(["X.esp".to_string(), "Y.esp".to_string()])), "{label}");

            // Re-enable A then B.
            let mut ab = list.clone();
            apply_tick_to_plugin_list(&mut ab, &a_names, false, remembered.get("A"));
            apply_tick_to_plugin_list(&mut ab, &b_names, false, remembered.get("B"));
            assert!(is_active(&ab, "X.esp"), "{label} A->B");
            assert!(is_active(&ab, "Y.esp"), "{label} A->B");

            // Re-enable B then A.
            let mut ba = list;
            apply_tick_to_plugin_list(&mut ba, &b_names, false, remembered.get("B"));
            apply_tick_to_plugin_list(&mut ba, &a_names, false, remembered.get("A"));
            assert!(is_active(&ba, "X.esp"), "{label} B->A");
            assert!(is_active(&ba, "Y.esp"), "{label} B->A");
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn bulk_untick_before_first_scan_walks_remaining_enabled_mods_once() {
        let root = std::env::temp_dir().join(format!(
            "nvf-untick-batch-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let home = EngineHome::new(root.join("home"));
        let mods = home.mods();
        let overwrite = home.overwrite();
        std::fs::create_dir_all(&overwrite).unwrap();
        std::fs::write(overwrite.join("ovr.esp"), b"esp").unwrap();
        for (folder, files) in [
            ("Sel1", &["p1.esp", "shared_sel.esp", "ovr.esp"][..]),
            ("Sel2", &["p2.esp", "shared_sel.esp"][..]),
            ("Sel3", &["shared_keep.esp"][..]),
            ("Empty1", &[][..]),
            ("Empty2", &[][..]),
            ("Keep1", &["shared_keep.esp"][..]),
            ("Keep2", &["other.esp"][..]),
        ] {
            let dir = mods.join(folder);
            std::fs::create_dir_all(&dir).unwrap();
            for f in files {
                std::fs::write(dir.join(f), b"esp").unwrap();
            }
        }
        let row = |name: &str, on: bool| ModRow {
            name: name.into(),
            on,
            separator: false,
            locked: false,
            colour: None,
            collapsed: false,
        };
        let rows = vec![
            row("Sel1", false),
            row("Sel2", false),
            row("Sel3", false),
            row("Empty1", false),
            row("Empty2", false),
            row("Keep1", true),
            row("Keep2", true),
        ];
        let mut visits = Vec::new();
        let out = untick_batch_keys_from_disk_with(
            &home,
            None,
            &rows,
            &["Sel1", "Sel2", "Sel3"],
            |name| visits.push(name.to_string()),
        );
        assert_eq!(visits, vec!["Keep1", "Keep2"], "must walk each remaining enabled mod only once");
        assert_eq!(out[0].1, HashSet::from(["p1.esp".to_string(), "shared_sel.esp".to_string()]));
        assert_eq!(out[1].1, HashSet::from(["p2.esp".to_string(), "shared_sel.esp".to_string()]));
        assert!(out[2].1.is_empty(), "shared_keep.esp stays active via Keep1");

        // Disabling empty target mods performs zero remaining-mod walks.
        let mut empty_visits = 0usize;
        let empty_out = untick_batch_keys_from_disk_with(
            &home,
            None,
            &rows,
            &["Empty1", "Empty2"],
            |_| empty_visits += 1,
        );
        assert_eq!(empty_visits, 0);
        assert!(empty_out.iter().all(|(owned, to_untick)| owned.is_empty() && to_untick.is_empty()));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn mod_cell_preserves_exact_column_x_across_empty_short_and_badged_cells() {
        let ctx = egui::Context::default();
        let st = crate::mods_table::ModTableState::default();
        let col_widths = st.column_widths(700.0);
        assert_eq!(col_widths.len(), 10);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 200.0));
        let mut row0_rects: Vec<egui::Rect> = Vec::new();
        let mut row1_rects: Vec<egui::Rect> = Vec::new();
        let mut row_lefts = [0.0f32; 2];

        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                focused: true,
                ..Default::default()
            },
            |ui| {
                for (row_idx, row_left) in row_lefts.iter_mut().enumerate() {
                    let frame_resp = Frame::new()
                        .inner_margin(Margin::symmetric(MOD_COL_MARGIN as i8, 1))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.x = MOD_COL_GAP;
                            ui.horizontal(|ui| {
                                let _ = ui.allocate_exact_size(Vec2::new(MOD_COL_GRIP, 18.0), Sense::hover());
                                mod_cell(ui, MOD_COL_BOX, |ui| {
                                    let mut on = true;
                                    ui.checkbox(&mut on, "");
                                });
                                let dst = if row_idx == 0 { &mut row0_rects } else { &mut row1_rects };
                                for &(col, w) in &col_widths {
                                    mod_cell(ui, w, |ui| {
                                        dst.push(ui.max_rect());
                                        match (row_idx, col) {
                                            (0, crate::mods_table::ModCol::Name) => {
                                                ui.add(egui::Label::new(RichText::new("Short").strong()).truncate());
                                            }
                                            (0, crate::mods_table::ModCol::Type) => {
                                                ui.label("data");
                                            }
                                            (0, crate::mods_table::ModCol::Tags | crate::mods_table::ModCol::Conflicts) => {}
                                            (1, crate::mods_table::ModCol::Name) => {
                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                    ui.label("missing");
                                                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                                        ui.add(egui::Label::new(RichText::new("A Very Long Badged Mod Name").strong()).truncate());
                                                    });
                                                });
                                            }
                                            (1, crate::mods_table::ModCol::Type) => {
                                                ui.label("game-root");
                                            }
                                            (1, crate::mods_table::ModCol::Tags) => {
                                                ui.label("ui, core");
                                            }
                                            (1, crate::mods_table::ModCol::Conflicts) => {
                                                ui.label("wins 2 · loses 1");
                                            }
                                            (_, crate::mods_table::ModCol::Compat) => {
                                                ui.label("Untested");
                                            }
                                            (_, crate::mods_table::ModCol::Flags) => {
                                                ui.label(if row_idx == 0 { "" } else { "Plug BSA" });
                                            }
                                            (_, crate::mods_table::ModCol::Version) => {
                                                ui.label(if row_idx == 0 { "" } else { "1.7" });
                                            }
                                            (_, crate::mods_table::ModCol::Installed) => {
                                                ui.label("2026-12-20");
                                            }
                                            (_, crate::mods_table::ModCol::Priority) => {
                                                ui.label(row_idx.to_string());
                                            }
                                            (_, crate::mods_table::ModCol::Plugins) => {
                                                ui.label("1");
                                            }
                                            _ => {}
                                        }
                                    });
                                }
                            });
                        });
                    *row_left = frame_resp.response.rect.left();
                }
            },
        );
        out.drop_without_applying_deltas();

        assert_eq!(row0_rects.len(), 10);
        assert_eq!(row1_rects.len(), 10);
        let mut expected_offset = MOD_COL_MARGIN + MOD_COL_GRIP + MOD_COL_BOX + 2.0 * MOD_COL_GAP;
        for (k, &(_, w)) in col_widths.iter().enumerate() {
            let r0 = row0_rects[k];
            let r1 = row1_rects[k];
            assert!(
                (r0.left() - r1.left()).abs() <= 0.5,
                "col {k}: row0 left {} != row1 left {}",
                r0.left(),
                r1.left()
            );
            let exp0 = row_lefts[0] + expected_offset;
            assert!(
                (r0.left() - exp0).abs() <= 0.5,
                "col {k}: row0 left {} != expected {exp0}",
                r0.left()
            );
            assert!(
                (r0.width() - w).abs() <= 0.5 && (r1.width() - w).abs() <= 0.5,
                "col {k}: width ({}, {}) != expected {w}",
                r0.width(),
                r1.width()
            );
            expected_offset += w + MOD_COL_GAP;
        }
    }

    #[test]
    fn compute_mod_flags_detects_plugins_bsa_dll_ini_mohidden_note_and_lock() {
        let files = vec![
            "mod.esp".into(),
            "mod - main.bsa".into(),
            "nvse/plugins/foo.dll".into(),
            "nvse/plugins/foo.ini".into(),
            "meshes/a.nif.mohidden".into(),
        ];
        let top_level = vec!["meta.ini".into(), "extra.ini".into()];
        let plugins = vec!["mod.esp".into()];
        let meta = scan::ModMetaIni {
            comments: "note here".into(),
            ..scan::ModMetaIni::default()
        };
        let (text, details) = compute_mod_flags(&files, &top_level, &plugins, "", Some(&meta), true);
        assert_eq!(text, "Plug BSA DLL INI Hid Note Lock");
        assert_eq!(details.len(), 7);
        assert!(details.iter().any(|d| d == "INI files: 2"), "meta.ini excluded, got {details:?}");

        let (empty, empty_details) = compute_mod_flags(&[], &["meta.ini".into()], &[], "   ", None, false);
        assert!(empty.is_empty());
        assert!(empty_details.is_empty());
    }

    #[test]
    fn selected_conflict_highlights_distinguishes_overriding_and_overwritten_mods() {
        let mut clashes: HashMap<String, Vec<Clash>> = HashMap::new();
        clashes.insert(
            "Mid".into(),
            vec![
                Clash { other: "Low".into(), files: vec!["a.dds".into()], wins: true },
                Clash { other: "High".into(), files: vec!["b.dds".into()], wins: false },
                Clash { other: "OtherSel".into(), files: vec!["c.dds".into()], wins: true },
            ],
        );
        let selected: HashSet<String> = ["Mid".into(), "OtherSel".into()].into_iter().collect();
        let (beats, loses) = selected_conflict_highlights(&selected, &clashes);
        assert_eq!(beats.get("High"), Some(&vec!["Mid".to_string()]));
        assert_eq!(loses.get("Low"), Some(&vec!["Mid".to_string()]));
        assert!(!beats.contains_key("OtherSel"));
        assert!(!loses.contains_key("OtherSel"));
    }
}
