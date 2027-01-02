//! Session-local composable filter bar for the Mods page (`#7235` M4, `#6923`).
//!
//! Always starts unfiltered on launch so mods never look unexpectedly hidden. Filters compose
//! with **AND** across groups (`State`, `Content`, `Compat`, `Tags`) and **OR** within each
//! multi-toggle group. Search matches mod name, folder type, tags, note, and Compat badge /
//! summary / DLL text.

use std::collections::BTreeSet;

use eframe::egui::{self, RichText};
use fnv_install::mod_order::ModLine;
use nvf_settings_layout::mod_runtime::CompatStatus;

use crate::app::Clash;
use crate::mods_table::ModRowSummary;
use crate::theme;

/// Extra per-mod content flags derived from cached scan files and clashes (rebuilt only on
/// `(mod_mutation_gen, notes_gen)` change).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) struct RowFilterExtras {
    pub has_hidden: bool,
    pub has_archive: bool,
    pub redundant: bool,
    /// True when the row's folder was successfully scanned (not missing/unreadable).
    pub scanned: bool,
}

/// Computes `.mohidden`, `.bsa`/`.ba2`, and 100%-overwritten (`redundant`) flags from cached
/// loose files and clashes. `complete` must be true for a mod to be marked `redundant`.
pub(in crate::app) fn compute_row_extras(
    files: &[String],
    clashes: &[Clash],
    scanned: bool,
    complete: bool,
) -> RowFilterExtras {
    let mut has_hidden = false;
    let mut has_archive = false;
    let mut active_files: std::collections::HashSet<String> = std::collections::HashSet::new();

    for f in files {
        let norm = f.replace('\\', "/");
        if norm.split('/').any(|seg| {
            let b = seg.as_bytes();
            b.len() >= 9 && b[b.len() - 9..].eq_ignore_ascii_case(b".mohidden")
        }) {
            has_hidden = true;
            continue;
        }
        let lower = norm.to_ascii_lowercase();
        if lower == "meta.ini" {
            continue;
        }
        if lower.ends_with(".bsa") || lower.ends_with(".ba2") {
            has_archive = true;
        }
        active_files.insert(lower);
    }

    let redundant = if !complete || active_files.is_empty() {
        false
    } else {
        let mut beaten: std::collections::HashSet<String> = std::collections::HashSet::new();
        for c in clashes {
            if !c.wins {
                for f in &c.files {
                    beaten.insert(f.replace('\\', "/").to_ascii_lowercase());
                }
            }
        }
        !beaten.is_empty() && active_files.iter().all(|f| beaten.contains(f))
    };

    RowFilterExtras {
        has_hidden,
        has_archive,
        redundant,
        scanned,
    }
}

/// Enabled / disabled state filter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum StateFilter {
    #[default]
    All,
    On,
    Off,
}

/// Content / structural flags (OR within group).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) struct ContentFlags {
    pub has_plugin: bool,
    pub has_archive: bool,
    pub has_hidden: bool,
    pub has_note: bool,
    pub conflicts: bool,
    pub winning: bool,
    pub losing: bool,
    pub redundant: bool,
    pub no_conflicts: bool,
    pub missing_folder: bool,
}

impl ContentFlags {
    pub(in crate::app) fn any(self) -> bool {
        self.has_plugin
            || self.has_archive
            || self.has_hidden
            || self.has_note
            || self.conflicts
            || self.winning
            || self.losing
            || self.redundant
            || self.no_conflicts
            || self.missing_folder
    }

    pub(in crate::app) fn count(self) -> usize {
        usize::from(self.has_plugin)
            + usize::from(self.has_archive)
            + usize::from(self.has_hidden)
            + usize::from(self.has_note)
            + usize::from(self.conflicts)
            + usize::from(self.winning)
            + usize::from(self.losing)
            + usize::from(self.redundant)
            + usize::from(self.no_conflicts)
            + usize::from(self.missing_folder)
    }
}

/// `#6923`-aligned compatibility filter flags (OR within group).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) struct CompatFlags {
    pub issues: bool,
    pub static_scanned: bool,
    pub verified: bool,
    pub built_in_or_emulated: bool,
    pub loads_only: bool,
    pub untested: bool,
}

impl CompatFlags {
    pub(in crate::app) fn any(self) -> bool {
        self.issues || self.static_scanned || self.verified || self.built_in_or_emulated || self.loads_only || self.untested
    }

    pub(in crate::app) fn count(self) -> usize {
        usize::from(self.issues)
            + usize::from(self.static_scanned)
            + usize::from(self.verified)
            + usize::from(self.built_in_or_emulated)
            + usize::from(self.loads_only)
            + usize::from(self.untested)
    }

    fn matches(self, status: CompatStatus) -> bool {
        (self.issues && status.is_issue())
            || (self.static_scanned && status == CompatStatus::StaticScanned)
            || (self.verified && status == CompatStatus::Verified)
            || (self.built_in_or_emulated && status.is_built_in_or_emulated())
            || (self.loads_only && status == CompatStatus::LoadsOnly)
            || (self.untested && status == CompatStatus::Untested)
    }
}

/// Composable session-local filter state for the Mods page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::app) struct ModFilters {
    pub state: StateFilter,
    pub content: ContentFlags,
    pub compat: CompatFlags,
    pub tags: BTreeSet<String>,
}

impl ModFilters {
    pub(in crate::app) fn active_count(&self) -> usize {
        usize::from(self.state != StateFilter::All)
            + self.content.count()
            + self.compat.count()
            + self.tags.len()
    }

    pub(in crate::app) fn is_active(&self) -> bool {
        self.active_count() > 0
    }

    pub(in crate::app) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Evaluates search text + all active filter groups for one row.
    ///
    /// Separators stay visible only when neither search nor any filter group is active.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn matches(
        &self,
        query_lower: &str,
        row: &ModLine,
        summary: &ModRowSummary,
        note: &str,
        row_tags: &[String],
        compat_status: Option<CompatStatus>,
        extras: RowFilterExtras,
    ) -> bool {
        let has_query = !query_lower.is_empty();
        if row.separator {
            return !has_query && !self.is_active();
        }
        if has_query && !matches_query(query_lower, row, summary, note) {
            return false;
        }
        if !self.matches_state(row) {
            return false;
        }
        if !self.matches_content(row, summary, note, extras) {
            return false;
        }
        if !self.matches_compat(compat_status.unwrap_or(CompatStatus::Untested)) {
            return false;
        }
        if !self.matches_tags(row_tags) {
            return false;
        }
        true
    }

    fn matches_state(&self, row: &ModLine) -> bool {
        match self.state {
            StateFilter::All => true,
            StateFilter::On => row.on,
            StateFilter::Off => !row.on,
        }
    }

    fn matches_content(&self, row: &ModLine, summary: &ModRowSummary, note: &str, extras: RowFilterExtras) -> bool {
        if !self.content.any() {
            return true;
        }
        (self.content.has_plugin && summary.plugin_count > 0)
            || (self.content.has_archive && extras.has_archive)
            || (self.content.has_hidden && extras.has_hidden)
            || (self.content.has_note && !note.trim().is_empty())
            || (self.content.conflicts && (summary.clash_counts.0 + summary.clash_counts.1) > 0)
            || (self.content.winning && summary.clash_counts.0 > 0)
            || (self.content.losing && summary.clash_counts.1 > 0)
            || (self.content.redundant && extras.redundant)
            || (self.content.no_conflicts
                && row.on
                && !summary.missing_folder
                && extras.scanned
                && summary.clash_counts == (0, 0))
            || (self.content.missing_folder && summary.missing_folder)
    }

    fn matches_compat(&self, status: CompatStatus) -> bool {
        if !self.compat.any() {
            return true;
        }
        self.compat.matches(status)
    }

    fn matches_tags(&self, row_tags: &[String]) -> bool {
        if self.tags.is_empty() {
            return true;
        }
        row_tags.iter().any(|t| self.tags.contains(&t.to_ascii_lowercase()))
    }

    /// Clears only the search text / filter groups hiding `row`, returning a brief human-readable
    /// note describing what was cleared (or `None` if nothing conflicted).
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn clear_conflicting_for(
        &mut self,
        search: &mut String,
        row: &ModLine,
        summary: &ModRowSummary,
        note: &str,
        row_tags: &[String],
        compat_status: Option<CompatStatus>,
        extras: RowFilterExtras,
    ) -> Option<String> {
        let mut cleared: Vec<&'static str> = Vec::new();
        let query_lower = search.trim().to_ascii_lowercase();
        if !query_lower.is_empty() && !matches_query(&query_lower, row, summary, note) {
            search.clear();
            cleared.push("search");
        }
        if !self.matches_state(row) {
            self.state = StateFilter::All;
            cleared.push("State");
        }
        if !self.matches_content(row, summary, note, extras) {
            self.content = ContentFlags::default();
            cleared.push("Content");
        }
        if !self.matches_compat(compat_status.unwrap_or(CompatStatus::Untested)) {
            self.compat = CompatFlags::default();
            cleared.push("Compat");
        }
        if !self.matches_tags(row_tags) {
            self.tags.clear();
            cleared.push("Tags");
        }
        if cleared.is_empty() {
            None
        } else {
            Some(format!("Cleared filter ({}) to show {}.", cleared.join(", "), row.name))
        }
    }
}

fn matches_query(query_lower: &str, row: &ModLine, summary: &ModRowSummary, note: &str) -> bool {
    row.name.to_ascii_lowercase().contains(query_lower)
        || summary.folder_kind.to_ascii_lowercase().contains(query_lower)
        || summary.joined_tags.to_ascii_lowercase().contains(query_lower)
        || note.to_ascii_lowercase().contains(query_lower)
        || summary.compat_badge.to_ascii_lowercase().contains(query_lower)
        || summary.compat_search_text.to_ascii_lowercase().contains(query_lower)
}

/// Renders the compact search box + `Filters` popover button, plus a removable active-chips strip
/// whenever any filter is active.
pub(in crate::app) fn render_filter_toolbar(
    ui: &mut egui::Ui,
    search: &mut String,
    find_focus: &mut bool,
    filters: &mut ModFilters,
    all_tags: &[String],
) {
    let count = filters.active_count();
    let btn_label = if count == 0 { "Filters".to_string() } else { format!("Filters ({count})") };

    ui.horizontal(|ui| {
        let find_w = (ui.available_width() - 96.0).max(80.0);
        let find = ui
            .add(theme::text_line(search).hint_text("Find mod, tag, note, DLL, or Compat").desired_width(find_w));
        if std::mem::take(find_focus) {
            find.request_focus();
        }
        theme::menu_button(ui, btn_label, |ui| {
            ui.set_min_width(180.0);
            ui.label(RichText::new("State").small().color(theme::p().accent_text));
            ui.horizontal(|ui| {
                theme::selectable_value(ui, &mut filters.state, StateFilter::All, "All");
                theme::selectable_value(ui, &mut filters.state, StateFilter::On, "On");
                theme::selectable_value(ui, &mut filters.state, StateFilter::Off, "Off");
            });
            ui.separator();
            ui.label(RichText::new("Content").small().color(theme::p().accent_text));
            ui.checkbox(&mut filters.content.has_plugin, "Has plugin");
            ui.checkbox(&mut filters.content.has_archive, "Has BSA/BA2 archive");
            ui.checkbox(&mut filters.content.has_hidden, "Has hidden files (.mohidden)");
            ui.checkbox(&mut filters.content.has_note, "Has note");
            ui.checkbox(&mut filters.content.conflicts, "Any conflict");
            ui.checkbox(&mut filters.content.winning, "Winning conflicts");
            ui.checkbox(&mut filters.content.losing, "Losing conflicts");
            ui.checkbox(&mut filters.content.redundant, "Redundant (100% overwritten)");
            ui.checkbox(&mut filters.content.no_conflicts, "No conflicts");
            ui.checkbox(&mut filters.content.missing_folder, "Missing folder");
            ui.separator();
            ui.label(RichText::new("Compat").small().color(theme::p().accent_text));
            ui.checkbox(&mut filters.compat.issues, "Compat issues");
            ui.checkbox(&mut filters.compat.static_scanned, "Static scanned / Scripts OK");
            ui.checkbox(&mut filters.compat.verified, "Verified");
            ui.checkbox(&mut filters.compat.built_in_or_emulated, "Built-in / Emulated");
            ui.checkbox(&mut filters.compat.loads_only, "Loads only");
            ui.checkbox(&mut filters.compat.untested, "Untested");
            if !all_tags.is_empty() {
                ui.separator();
                ui.label(RichText::new("Tags").small().color(theme::p().accent_text));
                egui::ScrollArea::vertical().max_height(140.0).show(ui, |ui| {
                    for tag in all_tags {
                        let key = tag.to_ascii_lowercase();
                        let mut on = filters.tags.contains(&key);
                        if ui.checkbox(&mut on, tag).changed() {
                            if on {
                                filters.tags.insert(key);
                            } else {
                                filters.tags.remove(&key);
                            }
                        }
                    }
                });
            }
            if filters.is_active() {
                ui.separator();
                if ui.add(theme::button(theme::Kind::Regular, "Clear filters")).clicked() {
                    filters.clear();
                    ui.close();
                }
            }
        })
        .on_hover_text("Compose filters (AND across groups, OR within a group). Session-only: resets on restart.");
    });

    if filters.is_active() {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 2.0);
            match filters.state {
                StateFilter::On => {
                    if ui.add(theme::button(theme::Kind::Regular, "On ×")).clicked() {
                        filters.state = StateFilter::All;
                    }
                }
                StateFilter::Off => {
                    if ui.add(theme::button(theme::Kind::Regular, "Off ×")).clicked() {
                        filters.state = StateFilter::All;
                    }
                }
                StateFilter::All => {}
            }
            if filters.content.has_plugin && ui.add(theme::button(theme::Kind::Regular, "Has plugin ×")).clicked() {
                filters.content.has_plugin = false;
            }
            if filters.content.has_archive && ui.add(theme::button(theme::Kind::Regular, "Has archive ×")).clicked() {
                filters.content.has_archive = false;
            }
            if filters.content.has_hidden && ui.add(theme::button(theme::Kind::Regular, "Hidden files ×")).clicked() {
                filters.content.has_hidden = false;
            }
            if filters.content.has_note && ui.add(theme::button(theme::Kind::Regular, "Has note ×")).clicked() {
                filters.content.has_note = false;
            }
            if filters.content.conflicts && ui.add(theme::button(theme::Kind::Regular, "Conflicts ×")).clicked() {
                filters.content.conflicts = false;
            }
            if filters.content.winning && ui.add(theme::button(theme::Kind::Regular, "Winning ×")).clicked() {
                filters.content.winning = false;
            }
            if filters.content.losing && ui.add(theme::button(theme::Kind::Regular, "Losing ×")).clicked() {
                filters.content.losing = false;
            }
            if filters.content.redundant && ui.add(theme::button(theme::Kind::Regular, "Redundant ×")).clicked() {
                filters.content.redundant = false;
            }
            if filters.content.no_conflicts && ui.add(theme::button(theme::Kind::Regular, "No conflicts ×")).clicked() {
                filters.content.no_conflicts = false;
            }
            if filters.content.missing_folder && ui.add(theme::button(theme::Kind::Regular, "Missing ×")).clicked() {
                filters.content.missing_folder = false;
            }
            if filters.compat.issues && ui.add(theme::button(theme::Kind::Regular, "Compat: Issues ×")).clicked() {
                filters.compat.issues = false;
            }
            if filters.compat.static_scanned && ui.add(theme::button(theme::Kind::Regular, "Compat: Static ×")).clicked() {
                filters.compat.static_scanned = false;
            }
            if filters.compat.verified && ui.add(theme::button(theme::Kind::Regular, "Compat: Verified ×")).clicked() {
                filters.compat.verified = false;
            }
            if filters.compat.built_in_or_emulated && ui.add(theme::button(theme::Kind::Regular, "Compat: Built-in/Emul. ×")).clicked() {
                filters.compat.built_in_or_emulated = false;
            }
            if filters.compat.loads_only && ui.add(theme::button(theme::Kind::Regular, "Compat: Loads only ×")).clicked() {
                filters.compat.loads_only = false;
            }
            if filters.compat.untested && ui.add(theme::button(theme::Kind::Regular, "Compat: Untested ×")).clicked() {
                filters.compat.untested = false;
            }
            let mut drop_tag: Option<String> = None;
            for tag in &filters.tags {
                if ui.add(theme::button(theme::Kind::Regular, format!("Tag: {tag} ×"))).clicked() {
                    drop_tag = Some(tag.clone());
                }
            }
            if let Some(tag) = drop_tag {
                filters.tags.remove(&tag);
            }
            if ui.add(theme::button(theme::Kind::Regular, "Clear all")).clicked() {
                filters.clear();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, on: bool) -> ModLine {
        ModLine::module(name, on)
    }

    fn summary(kind: &'static str, tags: &str, clashes: (usize, usize), plugins: usize, badge: &str, search_text: &str) -> ModRowSummary {
        ModRowSummary {
            priority: Some(0),
            separator_group_count: 0,
            joined_tags: tags.into(),
            missing_folder: false,
            folder_kind: kind,
            clash_counts: clashes,
            compat_rank: CompatStatus::Untested.severity_rank(),
            compat_badge: badge.into(),
            compat_search_text: search_text.into(),
            plugin_count: plugins,
        }
    }

    #[test]
    fn composes_and_across_groups_and_or_within_groups() {
        let mut f = ModFilters {
            state: StateFilter::On,
            compat: CompatFlags { issues: true, verified: true, ..Default::default() },
            tags: ["ui".to_string(), "audio".to_string()].into_iter().collect(),
            ..Default::default()
        };
        let s = summary("data", "ui, hud", (0, 0), 1, "Out of scope", "d3d9.dll injector");
        let tags = vec!["ui".to_string()];

        assert!(f.matches("", &row("MyMod", true), &s, "", &tags, Some(CompatStatus::OutOfScope), RowFilterExtras::default()));
        assert!(f.matches("", &row("MyMod", true), &s, "", &tags, Some(CompatStatus::Verified), RowFilterExtras::default()));
        assert!(!f.matches("", &row("MyMod", false), &s, "", &tags, Some(CompatStatus::OutOfScope), RowFilterExtras::default()), "Off fails State=On");
        assert!(!f.matches("", &row("MyMod", true), &s, "", &tags, Some(CompatStatus::Untested), RowFilterExtras::default()), "Untested fails Compat");
        assert!(!f.matches("", &row("MyMod", true), &s, "", &["meshes".into()], Some(CompatStatus::OutOfScope), RowFilterExtras::default()), "Tag mismatch fails Tags");

        f.clear();
        assert!(!f.is_active());
    }

    #[test]
    fn search_matches_compat_badge_and_summary_text() {
        let f = ModFilters::default();
        let s = summary("data", "", (0, 0), 0, "Overlaps Flashlight", "BetterFlashlightNVSE.ini d3d9");
        assert!(f.matches("flashlight", &row("ModX", true), &s, "", &[], Some(CompatStatus::Overlaps), RowFilterExtras::default()));
        assert!(f.matches("d3d9", &row("ModX", true), &s, "", &[], Some(CompatStatus::Overlaps), RowFilterExtras::default()));
        assert!(!f.matches("missing", &row("ModX", true), &s, "", &[], Some(CompatStatus::Overlaps), RowFilterExtras::default()));
    }

    #[test]
    fn clear_conflicting_for_clears_only_blocking_groups() {
        let mut f = ModFilters {
            state: StateFilter::Off,
            compat: CompatFlags { verified: true, ..Default::default() },
            tags: ["ui".to_string()].into_iter().collect(),
            ..Default::default()
        };
        let mut search = "other".to_string();
        let s = summary("data", "ui", (0, 0), 1, "Missing (2)", "FooFunc");
        let note = f
            .clear_conflicting_for(&mut search, &row("Target", true), &s, "", &["ui".into()], Some(CompatStatus::ScriptIssues), RowFilterExtras::default())
            .expect("should report cleared groups");

        assert!(search.is_empty());
        assert_eq!(f.state, StateFilter::All);
        assert!(!f.compat.any());
        // Non-conflicting Tags filter stays intact!
        assert!(f.tags.contains("ui"));
        assert!(note.contains("search") && note.contains("State") && note.contains("Compat"));
    }

    #[test]
    fn compute_row_extras_detects_redundant_hidden_and_archives() {
        let files = vec![
            "meta.ini".into(),
            "textures/a.dds".into(),
            "meshes/b.nif".into(),
            "meshes/old.nif.mohidden".into(),
            "Mod.bsa".into(),
        ];
        let partial = vec![Clash {
            other: "Winner".into(),
            files: vec!["textures/a.dds".into()],
            wins: false,
        }];
        let ex1 = compute_row_extras(&files, &partial, true, true);
        assert!(ex1.has_hidden);
        assert!(ex1.has_archive);
        assert!(!ex1.redundant);

        let total = vec![Clash {
            other: "Winner".into(),
            files: vec!["textures/a.dds".into(), "meshes/b.nif".into(), "Mod.bsa".into()],
            wins: false,
        }];
        let ex2 = compute_row_extras(&files, &total, true, true);
        assert!(ex2.redundant);
        // Incomplete scan must never mark a mod redundant.
        let ex_incomplete = compute_row_extras(&files, &total, true, false);
        assert!(!ex_incomplete.redundant);
        // Exact `.mohidden` segment counts as hidden.
        let ex_exact = compute_row_extras(&[".mohidden".into()], &[], true, true);
        assert!(ex_exact.has_hidden);

        // Redundant filter matches ex2 and not ex1
        let f = ModFilters {
            content: ContentFlags { redundant: true, ..Default::default() },
            ..Default::default()
        };
        let s = summary("data", "", (0, 1), 0, "", "");
        assert!(f.matches("", &row("M", true), &s, "", &[], None, ex2));
        assert!(!f.matches("", &row("M", true), &s, "", &[], None, ex1));

        // NoConflicts requires enabled, scanned, non-missing row.
        let f_nc = ModFilters {
            content: ContentFlags { no_conflicts: true, ..Default::default() },
            ..Default::default()
        };
        let s_clean = summary("data", "", (0, 0), 0, "", "");
        let scanned_ex = RowFilterExtras { scanned: true, ..Default::default() };
        assert!(f_nc.matches("", &row("M", true), &s_clean, "", &[], None, scanned_ex));
        assert!(!f_nc.matches("", &row("M", false), &s_clean, "", &[], None, scanned_ex));
        assert!(!f_nc.matches("", &row("M", true), &s_clean, "", &[], None, RowFilterExtras::default()));
    }
}
