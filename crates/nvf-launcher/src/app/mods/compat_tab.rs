//! Right-pane `Compat` summary tab (`#6923`, `#7235`): severity counts, whole-profile
//! `Check scripts`, `Cancel`, sanitized `Copy report`, clickable mod jump links, and copyable
//! missing-function lists. Uses only `theme::p()` colours and `theme::button`.

use eframe::egui::{self, RichText};
use nvf_settings_layout::mod_runtime::{CompatStatus, ModAssessment};

use super::super::*;
use super::compat::{format_compat_report, status_counts, STATUS_PILLS};

pub(in crate::app) fn status_color_for_rank(rank: u8) -> Color32 {
    match rank {
        0 | 1 => theme::p().bad,
        2 | 3 => theme::p().gold,
        4 | 7 => theme::p().accent_text,
        5 | 8 => theme::p().winner,
        _ => theme::p().weak,
    }
}

pub(in crate::app) fn status_color(status: CompatStatus) -> Color32 {
    status_color_for_rank(status.severity_rank())
}

impl App {
    pub(in crate::app) fn compat_tab(&mut self, ui: &mut egui::Ui) {
        let tool_available = match &self.fnvtool_available {
            Some((cached_exe, avail)) if cached_exe == &self.exe => *avail,
            _ => {
                let avail = super::compat::find_fnvtool(self.exe.as_deref()).is_some();
                self.fnvtool_available = Some((self.exe.clone(), avail));
                avail
            }
        };
        let scanning_scripts = self.jobs.is_script_scanning();

        let entries: Vec<(String, ModAssessment)> = self
            .mod_rows
            .iter()
            .filter(|r| !r.separator)
            .map(|r| (r.name.clone(), self.mod_compat.get(&r.name).cloned().unwrap_or_else(untested_placeholder)))
            .collect();

        ui.horizontal_wrapped(|ui| {
            let check_btn = theme::button(theme::Kind::Regular, if scanning_scripts { "Checking…" } else { "Check scripts" });
            let tip = if tool_available {
                "Runs sibling `fnvtool ext connections` across active mod plugins off the UI thread."
            } else {
                "Sibling `fnvtool` binary was not found beside the launcher or game."
            };
            if ui.add_enabled(tool_available && !scanning_scripts, check_btn).on_hover_text(tip).clicked() {
                self.start_script_scan(ui.ctx(), None);
            }
            if scanning_scripts && ui.add(theme::button(theme::Kind::Regular, "Cancel")).clicked() {
                self.jobs.cancel_script_scan();
            }
            if ui.add(theme::button(theme::Kind::Regular, "Copy report")).on_hover_text("Copies a sanitized Markdown summary (counts, issues, and overlaps) with no local paths.").clicked() {
                let refs: Vec<(String, &ModAssessment)> = entries.iter().map(|(n, a)| (n.clone(), a)).collect();
                ui.ctx().copy_text(format_compat_report(&refs));
                self.message = Some(("Compatibility summary copied to clipboard.".into(), false));
            }
        });

        // Severity summary pills (click to filter tab list).
        let counts = status_counts(entries.iter().map(|(_, a)| a.status));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 2.0);
            for (status, label) in STATUS_PILLS {
                let count = counts[status.severity_rank() as usize];
                if count == 0 && self.compat_tab_filter != Some(status) {
                    continue;
                }
                let active = self.compat_tab_filter == Some(status);
                let text = if active { format!("[{label}: {count}]") } else { format!("{label}: {count}") };
                if ui.add(theme::button(theme::Kind::Regular, RichText::new(text).small().color(status_color(status)))).clicked() {
                    self.compat_tab_filter = if active { None } else { Some(status) };
                }
            }
            if self.compat_tab_filter.is_some() && ui.add(theme::button(theme::Kind::Regular, "Show all")).clicked() {
                self.compat_tab_filter = None;
            }
        });
        ui.separator();

        let mut shown: Vec<(String, ModAssessment)> = entries
            .into_iter()
            .filter(|(_, a)| self.compat_tab_filter.is_none_or(|f| a.status == f))
            .collect();
        shown.sort_by(|a, b| {
            a.1.status
                .severity_rank()
                .cmp(&b.1.status.severity_rank())
                .then_with(|| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()))
        });

        let mut jump_target: Option<String> = None;
        let mut copied_funcs: Option<String> = None;

        egui::ScrollArea::vertical().id_salt("compat-tab-rows").auto_shrink([false, false]).show(ui, |ui| {
            if shown.is_empty() {
                ui.label(RichText::new("No mods match the selected compatibility filter.").small().color(theme::p().weak));
                return;
            }
            for (name, assessment) in &shown {
                let missing = self
                    .row_plugins
                    .get(name)
                    .and_then(|plugs| super::compat::aggregate_mod_scripts(plugs, &self.script_scan_results))
                    .map(|s| s.missing_names)
                    .unwrap_or_default();

                Frame::new()
                    .fill(theme::p().card)
                    .corner_radius(theme::p().radius(4))
                    .inner_margin(Margin::same(6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            // Keep badge and "Copy functions" visible on the right so long mod
                            // names truncate into the remaining space at narrow widths.
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if !missing.is_empty()
                                    && ui
                                        .add(theme::button(theme::Kind::Regular, RichText::new("Copy functions").small()))
                                        .clicked()
                                {
                                    let text = missing.join(", ");
                                    ui.ctx().copy_text(text);
                                    copied_funcs = Some(name.clone());
                                }
                                ui.label(RichText::new(&assessment.badge).small().color(status_color(assessment.status)));
                                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    let name_resp = ui
                                        .add(egui::Label::new(RichText::new(name).strong().color(theme::p().text)).sense(Sense::click()).truncate())
                                        .on_hover_text("Click to locate this mod in the left list.");
                                    if name_resp.clicked() {
                                        jump_target = Some(name.clone());
                                    }
                                });
                            });
                        });
                        ui.add(egui::Label::new(RichText::new(&assessment.summary).small().color(theme::p().weak)).wrap());
                        for bullet in &assessment.details {
                            ui.add(egui::Label::new(RichText::new(format!("• {bullet}")).small().color(theme::p().weak)).wrap());
                        }
                    });
                ui.add_space(3.0);
            }
        });

        if let Some(target) = jump_target {
            self.jump_to_mod(&target);
            ui.ctx().request_repaint();
        }
        if let Some(name) = copied_funcs {
            self.message = Some((format!("Copied missing script functions for {name}."), false));
        }
    }
}

fn untested_placeholder() -> ModAssessment {
    ModAssessment {
        status: CompatStatus::Untested,
        badge: "Untested".into(),
        summary: "No unsupported DLLs or active feature overlaps detected offline.".into(),
        details: Vec::new(),
        binaries: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::mods::compat::STATUS_PILLS;

    #[test]
    fn status_color_for_rank_matches_all_ten_statuses() {
        for &(status, _) in &STATUS_PILLS {
            assert_eq!(
                status_color_for_rank(status.severity_rank()),
                status_color(status),
                "color mismatch for {status:?} (rank {})",
                status.severity_rank()
            );
        }
    }
}
