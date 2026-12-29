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
/// open. A click on it toggles the fold.
pub(in crate::app) fn fold_mark(ui: &mut egui::Ui, folded: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(12.0, 12.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let c = rect.center();
    let colour = if resp.hovered() { theme::p().gold } else { theme::p().weak };
    let points = if folded {
        vec![egui::pos2(c.x - 2.0, c.y - 4.0), egui::pos2(c.x + 3.5, c.y), egui::pos2(c.x - 2.0, c.y + 4.0)]
    } else {
        vec![egui::pos2(c.x - 4.0, c.y - 2.0), egui::pos2(c.x + 4.0, c.y - 2.0), egui::pos2(c.x, c.y + 3.5)]
    };
    ui.painter().add(egui::Shape::convex_polygon(points, colour, Stroke::NONE));
    resp
}

/// One fixed-width cell of the mod table.
pub(in crate::app) fn mod_cell(ui: &mut egui::Ui, width: f32, add: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(Vec2::new(width, 18.0), Layout::left_to_right(Align::Center), |ui| {
        ui.set_width(width);
        add(ui);
    });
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


impl App {
    /// The room the mod table's fixed columns take, the name column aside.
    pub(in crate::app) fn mod_fixed_width(&self) -> f32 {
        let mut w = MOD_COL_TYPE + MOD_COL_TAGS + MOD_COL_CONFLICTS + 3.0 * MOD_COL_GAP;
        if self.mod_col_priority {
            w += MOD_COL_PRIORITY + MOD_COL_GAP;
        }
        if self.mod_col_plugins {
            w += MOD_COL_PLUGINS + MOD_COL_GAP;
        }
        w
    }

    /// The room the name column gets in a table `width` points wide.
    pub(in crate::app) fn mod_name_width(&self, width: f32) -> f32 {
        (width - MOD_COL_MARGIN * 2.0 - MOD_COL_GRIP - MOD_COL_BOX - 2.0 * MOD_COL_GAP - self.mod_fixed_width()).max(80.0)
    }

    /// The mod table's header: the column names, and the menu for the optional columns.
    pub(in crate::app) fn mod_header(&mut self, ui: &mut egui::Ui, name_w: f32) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = MOD_COL_GAP;
            ui.add_space(MOD_COL_MARGIN + MOD_COL_GRIP + MOD_COL_BOX + 2.0 * MOD_COL_GAP);
            mod_cell(ui, name_w, |ui| {
                ui.label(RichText::new("Mod").small().color(theme::p().accent_text)).on_hover_text("Search matches a mod's name, type, tags and note.");
            });
            mod_cell(ui, MOD_COL_TYPE, |ui| {
                ui.label(RichText::new("Type").small().color(theme::p().accent_text));
            });
            mod_cell(ui, MOD_COL_TAGS, |ui| {
                ui.label(RichText::new("Tags").small().color(theme::p().accent_text));
            });
            // The columns menu sits inside the last fixed cell, so the header is no wider
            // than a row: a wider header widens the scroll area and every row after it.
            let last = !self.mod_col_priority && !self.mod_col_plugins;
            mod_cell(ui, MOD_COL_CONFLICTS, |ui| {
                ui.label(RichText::new("Conflicts").small().color(theme::p().accent_text));
                if last {
                    self.mod_columns_menu(ui);
                }
            });
            if self.mod_col_priority {
                let last = !self.mod_col_plugins;
                mod_cell(ui, MOD_COL_PRIORITY, |ui| {
                    ui.label(RichText::new("Priority").small().color(theme::p().accent_text));
                    if last {
                        self.mod_columns_menu(ui);
                    }
                });
            }
            if self.mod_col_plugins {
                mod_cell(ui, MOD_COL_PLUGINS, |ui| {
                    ui.label(RichText::new("Plugins").small().color(theme::p().accent_text));
                    self.mod_columns_menu(ui);
                });
            }
        });
        ui.separator();
    }

    /// The header's menu for the optional columns.
    pub(in crate::app) fn mod_columns_menu(&mut self, ui: &mut egui::Ui) {
        theme::menu_button(ui, "…", |ui| {
            ui.checkbox(&mut self.mod_col_priority, "Priority");
            ui.checkbox(&mut self.mod_col_plugins, "Plugin count");
        })
        .on_hover_text("Columns. Priority and plugin count start hidden.");
    }

    pub(in crate::app) fn mod_column(&mut self, ui: &mut egui::Ui) {
        let mods_on = self.mod_rows.iter().filter(|r| r.on).count();
        let mods_all = self.mod_rows.len();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Mod list").small().color(theme::p().accent_text)).on_hover_text("Right-click a mod. Double-click a separator to rename it.");
            ui.label(RichText::new(format!("{mods_on} on / {mods_all}")).small().color(theme::p().weak)).on_hover_text("Enabled mods, and every mod in the list.");
        });
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 140.0).max(80.0);
            let find = ui.add(theme::text_line(&mut self.mod_find).hint_text("Find a mod").desired_width(width));
            // Ctrl+F focused it (`mods_page` set the flag this frame).
            if std::mem::take(&mut self.find_focus) {
                find.request_focus();
            }
            egui::ComboBox::from_id_salt("mod-filter")
                .width(132.0)
                .selected_text(MOD_FILTERS.get(self.mod_filter as usize).copied().unwrap_or(MOD_FILTERS[0]))
                .show_ui(ui, |ui| {
                    for (id, label) in MOD_FILTERS.iter().enumerate() {
                        theme::selectable_value(ui, &mut self.mod_filter, id as u8, *label);
                    }
                })
                .response
                .on_hover_text("Which mods the list shows.");
        });
        self.mod_rename_line(ui);
        self.mod_recycle_line(ui);
        self.sep_colour_line(ui);
        let mod_find = self.mod_find.trim().to_ascii_lowercase();
        // The mod the picked plugin's origin names (the Origin column), on or off.
        let marked = self.picked_plugin.clone().and_then(|key| {
            let in_data = self.game().is_some_and(|g| g.data_file(&key).is_some());
            match self.plugin_origin(&key, in_data) {
                Some(Origin::Mod(name) | Origin::Off(name)) => Some(name),
                _ => None,
            }
        });
        // One name width for the header and every row, from the room outside the scroll area:
        // inside it the width follows the last frame's content, so it drifts row to row.
        let name_w = self.mod_name_width(ui.available_width() - ui.spacing().scroll.allocated_width());
        egui::ScrollArea::both().id_salt("mod-folders").auto_shrink([false, false]).show(ui, |ui| {
            if self.mod_rows.is_empty() {
                ui.label(RichText::new("No mods in the mods folder.").small().color(theme::p().weak));
                return;
            }
            self.mod_header(ui, name_w);
            let n = self.mod_rows.len();
            let mut moved: Option<(usize, usize)> = None;
            let mut menu: Option<ModAct> = None;
            let mut rects = Vec::with_capacity(n);
            for i in 0..n {
                let name = self.mod_rows[i].name.clone();
                let separator = self.mod_rows[i].separator;
                let locked = self.mod_rows[i].locked;
                if !self.mod_row_visible(i, &mod_find) {
                    rects.push(egui::Rect::NOTHING);
                    continue;
                }
                let mut on = self.mod_rows[i].on;
                let dragged = self.mod_drag == Some(i);
                let shown = marked.as_deref() == Some(name.as_str());
                let selected = self.mod_selected.contains(&name);
                let fill = if dragged || shown || selected { theme::p().selected } else { theme::p().card };
                let stroke = if dragged || shown || selected { Stroke::new(1.0, if (shown || selected) && !dragged { theme::p().gold } else { theme::p().gold_dim }) } else { Stroke::NONE };
                let mut box_changed = false;
                let mut fold_toggle = false;
                let warning = crate::modlist::folder_kind(self.folder_files.get(&name).map(Vec::as_slice).unwrap_or(&[]));
                let kind = self.folder_types.get(&name).copied().unwrap_or("");
                let count = self.folder_counts.get(&name).copied().unwrap_or(0);
                let (wins, loses, won_files, lost_files) = self.clashes.get(&name).map(|notes| conflict_counts(notes)).unwrap_or((0, 0, 0, 0));
                let source = self.mod_sources.get(&name).cloned();
                let tags = self.mod_tags.get(&name.to_ascii_lowercase()).map(|tags| tags.join(", "));
                let row = ui.scope_builder(egui::UiBuilder::new().id_salt(("mod-folder", i)).sense(Sense::click_and_drag()), |ui| {
                    Frame::new().fill(theme::box_fill(ui, fill)).stroke(stroke).corner_radius(theme::p().radius(4)).inner_margin(Margin::symmetric(MOD_COL_MARGIN as i8, 2)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.x = MOD_COL_GAP;
                        ui.horizontal(|ui| {
                            let (grip, _) = ui.allocate_exact_size(Vec2::new(MOD_COL_GRIP, 18.0), Sense::hover());
                            let c = if dragged { theme::p().gold } else { theme::p().weak };
                            for k in [-4.0, 0.0, 4.0] {
                                let y = grip.center().y + k;
                                ui.painter().line_segment([egui::pos2(grip.left() + 1.0, y), egui::pos2(grip.right() - 1.0, y)], Stroke::new(1.5, c));
                            }
                            if separator {
                                let folded = self.mod_rows[i].collapsed;
                                let colour = self.mod_rows[i].colour.map(|[red, green, blue]| Color32::from_rgb(red, green, blue)).unwrap_or(theme::p().separator);
                                let group = self.mod_rows[i + 1..].iter().take_while(|r| !r.separator).count();
                                mod_cell(ui, MOD_COL_BOX, |ui| {
                                    if fold_mark(ui, folded).clicked() {
                                        fold_toggle = true;
                                    }
                                });
                                let label = ui.add(egui::Label::new(RichText::new(format!("— {name}")).color(colour)).truncate());
                                label.on_hover_text("Separator. Not a mod. Double-click to rename it; drag it to move its group.");
                                if group > 0 {
                                    let text = if folded { format!("{group} collapsed") } else { format!("{group} mods") };
                                    let why = if folded { "The mods under this separator are hidden. Click the arrow to expand it." } else { "The mods under this separator. Click the arrow to collapse it." };
                                    ui.label(RichText::new(text).small().color(theme::p().weak)).on_hover_text(why);
                                }
                            } else {
                                if ui.checkbox(&mut on, "").changed() {
                                    box_changed = true;
                                }
                                mod_cell(ui, name_w, |ui| {
                                    let label = ui.add(egui::Label::new(RichText::new(&name).strong()).truncate());
                                    if let Some(from) = &source {
                                        label.on_hover_text(from.clone());
                                    }
                                    if locked {
                                        lock_mark(ui, theme::p().weak).on_hover_text("Locked: a drag leaves this row where it is.");
                                    }
                                    if self.mod_missing.contains(&name.to_ascii_lowercase()) {
                                        ui.label(RichText::new("missing").small().color(theme::p().bad)).on_hover_text("This mod's folder is not in the mods folder. It keeps its place and its plugins' places until you remove it.");
                                    } else if !warning.is_empty() {
                                        let why = if warning == "empty" { "This folder is empty." } else { "This folder has no game files." };
                                        warn_mark(ui, theme::p().bad).on_hover_text(why);
                                    }
                                    if shown {
                                        ui.label(RichText::new("clicked plugin").small().color(theme::p().accent_text)).on_hover_text("The plugin you clicked is in this mod.");
                                    }
                                });
                                mod_cell(ui, MOD_COL_TYPE, |ui| {
                                    if !kind.is_empty() {
                                        let why = match kind {
                                            "data" => "Files the game reads below Data.",
                                            "game-root" => "Files that sit beside the game's program (a .dll, an .ini, an .exe).",
                                            "data+game-root" => "Both: Data files, and files beside the game's program.",
                                            "linked" => "A folder the launcher reads where it is, not from the mods folder.",
                                            _ => "",
                                        };
                                        ui.label(RichText::new(kind).small().color(if kind == "linked" { theme::p().gold } else { theme::p().weak })).on_hover_text(why);
                                    }
                                });
                                mod_cell(ui, MOD_COL_TAGS, |ui| {
                                    if let Some(tags) = &tags {
                                        ui.add(egui::Label::new(RichText::new(tags.clone()).small().color(theme::p().weak)).truncate()).on_hover_text(tags.clone());
                                    }
                                });
                                mod_cell(ui, MOD_COL_CONFLICTS, |ui| {
                                    if wins + loses > 0 {
                                        let colour = if loses > 0 { theme::p().loser } else { theme::p().winner };
                                        ui.add(egui::Label::new(RichText::new(format!("wins {wins} · loses {loses}")).small().color(colour)).truncate())
                                            .on_hover_text(format!("{wins} other mods whose copy of a shared file is skipped for this one, {loses} whose copy is used instead of it. {won_files} files won, {lost_files} lost. The paths are in the Conflicts tab."));
                                    }
                                });
                                if self.mod_col_priority {
                                    let real_at = self.mod_rows.iter().take(i + 1).filter(|r| !r.separator).count();
                                    let prio = crate::modlist::priority(real_at.saturating_sub(1));
                                    mod_cell(ui, MOD_COL_PRIORITY, |ui| {
                                        ui.label(RichText::new(prio.to_string()).small().monospace().color(theme::p().weak)).on_hover_text("Priority. A higher number sits lower and wins a loose-file conflict.");
                                    });
                                }
                                if self.mod_col_plugins {
                                    mod_cell(ui, MOD_COL_PLUGINS, |ui| {
                                        if count > 0 {
                                            ui.label(RichText::new(count.to_string()).small().color(theme::p().weak)).on_hover_text("Plugins in this folder.");
                                        }
                                    });
                                }
                            }
                        });
                    });
                });
                if box_changed {
                    self.set_mod_on(i, on);
                }
                if fold_toggle {
                    self.mod_rows[i].collapsed = !self.mod_rows[i].collapsed;
                    self.mods_dirty = true;
                }
                let resp = row.response;
                let shared = self.shared_paths(&name);
                let folded = self.mod_rows[i].collapsed;
                let fold_all = (self.mod_rows.iter().any(|r| r.separator && !r.collapsed), self.mod_rows.iter().any(|r| r.separator && r.collapsed));
                resp.container_context_menu(|ui| {
                    Self::mod_row_menu(ui, on, i, n, !shared.is_empty(), locked, separator, folded, fold_all, self.plugin_only_folder.as_deref() == Some(name.as_str()), &shared, self.drag_undo.is_some(), &mut menu);
                });
                if resp.secondary_clicked() && !separator {
                    self.mod_selected.right_click(&name);
                }
                if separator && resp.double_clicked() {
                    menu = Some(ModAct::RenameSeparator(i));
                }
                if resp.clicked() && !separator {
                    let (ctrl, shift) = ui.input(|i| (i.modifiers.ctrl || i.modifiers.command, i.modifiers.shift));
                    let visible: Vec<&str> = (0..n).filter(|&j| !self.mod_rows[j].separator && self.mod_row_visible(j, &mod_find)).map(|j| self.mod_rows[j].name.as_str()).collect();
                    self.mod_selected.click(crate::mod_select::ClickKind::from_modifiers(ctrl, shift), &name, &visible);
                }
                if resp.drag_started_by(egui::PointerButton::Primary) && mod_find.is_empty() && self.mod_filter == 0 && !locked {
                    self.mod_drag = Some(i);
                }
                if self.mod_jump && shown {
                    ui.scroll_to_rect(resp.rect, Some(Align::Center));
                    self.mod_jump = false;
                }
                let _ = resp.clone().on_hover_cursor(egui::CursorIcon::Grab);
                rects.push(resp.rect);
            }
            if mod_find.is_empty() && self.mod_filter == 0 { if let Some(from) = self.mod_drag {
                let ctx = ui.ctx().clone();
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                if let Some(pos) = ctx.pointer_latest_pos() {
                    // Only the rows on screen: a folded group's rows are not drawn, and a gap
                    // is the index of the row it lands above (or `n` at the end).
                    let shown: Vec<(usize, egui::Rect)> = rects.iter().copied().enumerate().filter(|(_, rect)| *rect != egui::Rect::NOTHING).collect();
                    let centers: Vec<f32> = shown.iter().map(|(_, rect)| rect.center().y).collect();
                    let at = insertion_index(&centers, pos.y);
                    let gap = shown.get(at).map_or(n, |(index, _)| *index);
                    if let (Some((_, first)), Some((_, last))) = (shown.first(), shown.last()) {
                        let y = if let Some((_, rect)) = shown.get(at) { rect.top() - ui.spacing().item_spacing.y / 2.0 } else { last.bottom() + ui.spacing().item_spacing.y / 2.0 };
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
                        self.mod_drag = None;
                        moved = Some((from, gap));
                    }
                }
            }
            }
            if let Some((from, gap)) = moved {
                let prior = self.mod_rows.clone();
                // A separator takes its group with it; a mod goes alone.
                let next = if prior.get(from).is_some_and(|r| r.separator) { move_group(&prior, from, gap) } else { reorder_mods(&prior, from, move_target(from, gap)) };
                if next != prior {
                    self.drag_undo = Some(prior);
                    self.mod_rows = next;
                    self.mods_dirty = true;
                    self.recompute_clashes();
                }
            }
            if let Some(act) = menu {
                self.apply_mod_act(act);
            }
        });
    }


    pub(in crate::app) fn set_mod_on(&mut self, index: usize, on: bool) {
        let Some(row) = self.mod_rows.get(index) else { return };
        if row.separator || row.on == on {
            return;
        }
        let folder = row.name.clone();
        self.mod_rows[index].on = on;
        self.bump_mod_mutation();
        let keys: HashSet<String> = self.plugin_home.iter().filter(|(_, owned)| *owned == &folder).map(|(key, _)| key.clone()).collect();
        // A plugin already in the game Data folder stays on when this folder is turned off.
        let in_data: HashSet<String> = self.game().map(|g| keys.iter().filter(|name| g.data_file(name).is_some()).cloned().collect()).unwrap_or_default();
        if on {
            let remembered = self.plugin_ticks.get(&folder).cloned();
            if let Some(home) = self.home.clone() {
                let mut names: Vec<String> = plugins::plugins_in_tree(&home.mods().join(&folder)).into_iter().map(|(n, _)| n).collect();
                let gone = self.mod_missing.contains(&folder.to_ascii_lowercase());
                if gone {
                    names = keys.iter().cloned().collect();
                }
                if let Some(list) = &mut self.mods {
                    // A missing mod's plugins have no file: only lines already there are ticked.
                    if !gone {
                        list.add_new(&names);
                    }
                    for entry in &mut list.entries {
                        let key = entry.name.to_ascii_lowercase();
                        if !names.iter().any(|n| n.eq_ignore_ascii_case(&key)) {
                            continue;
                        }
                        let restore = remembered.as_ref().is_none_or(|set| set.is_empty() || set.iter().any(|n| n.eq_ignore_ascii_case(&entry.name)));
                        entry.active = restore;
                    }
                }
            }
        } else if let Some(list) = &mut self.mods {
            // Unticking a mod unticks its plugins and leaves them in the load order.
            let mut remembered = HashSet::new();
            for entry in &mut list.entries {
                if entry.name.eq_ignore_ascii_case("FalloutNV.esm") {
                    continue;
                }
                let key = entry.name.to_ascii_lowercase();
                if keys.contains(&key) && !in_data.contains(&key) {
                    if entry.active {
                        remembered.insert(entry.name.clone());
                    }
                    entry.active = false;
                }
            }
            self.plugin_ticks.insert(folder.clone(), remembered);
        } else {
            self.plugin_ticks.insert(folder.clone(), HashSet::new());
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
        self.mods_dirty = true;
        self.recompute_clashes();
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


    pub(in crate::app) fn mod_row_visible(&self, index: usize, find: &str) -> bool {
        let Some(row) = self.mod_rows.get(index) else { return false };
        if row.separator {
            return find.is_empty() && self.mod_filter == 0;
        }
        // A folded separator hides the mods of its group, up to the next separator.
        if folded_below(&self.mod_rows, index) {
            return false;
        }
        if !find.is_empty() {
            let kind = self.folder_types.get(&row.name).copied().unwrap_or("");
            let note = self.mod_notes.get(&row.name).map(String::as_str).unwrap_or("");
            let tagged = self.mod_tags.get(&row.name.to_ascii_lowercase()).is_some_and(|tags| tags.iter().any(|tag| tag.to_ascii_lowercase().contains(find)));
            let hit = row.name.to_ascii_lowercase().contains(find) || kind.contains(find) || note.to_ascii_lowercase().contains(find) || tagged;
            if !hit {
                return false;
            }
        }
        match self.mod_filter {
            1 => row.on,
            2 => !row.on,
            3 => self.clashes.contains_key(&row.name),
            4 => self.folder_counts.get(&row.name).copied().unwrap_or(0) > 0,
            _ => true,
        }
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
            self.mods_dirty = true;
            self.recompute_clashes();
        }
    }

    /// Turns the selected mods on or off, in the list's order, so the same selection always
    /// ends the same way (#4589).
    pub(in crate::app) fn set_selected_mods(&mut self, on: bool) {
        let indexes: Vec<usize> = self.mod_rows.iter().enumerate().filter(|(_, r)| !r.separator && self.mod_selected.contains(&r.name)).map(|(i, _)| i).collect();
        for index in indexes {
            self.set_mod_on(index, on);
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
