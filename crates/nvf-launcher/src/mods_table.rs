//! Mods page column table model, `[Launcher]` INI view-state codec, O(N) row cache,
//! view-only sort, virtualization math, and sticky-header `ScrollArea::both().show_rows` table
//! helper (MO2 parity plan X4a + X4b, #7235).

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use eframe::egui::{self, Align, CursorIcon, Layout, Rect, RichText, Sense, Stroke, UiBuilder, Vec2};
use fnv_install::mod_order::ModLine;
use fnv_install::{ini_get, ini_set};

/// Leading drag-grip width in points (matches `app.rs`).
pub const MOD_COL_GRIP: f32 = 14.0;
/// Enable/disable checkbox width in points (matches `app.rs`).
pub const MOD_COL_BOX: f32 = 18.0;
/// Horizontal gap between table cells in points (matches `app.rs`).
pub const MOD_COL_GAP: f32 = 6.0;
/// Inner horizontal row margin in points (matches `app.rs`).
pub const MOD_COL_MARGIN: f32 = 6.0;
/// Default width for the `Compat` column in points (matches `#10194`).
pub const MOD_COL_COMPAT: f32 = 104.0;
/// Minimum auto-sized `Mod` column width when the user has not explicitly pinned its width.
const AUTO_NAME_MIN_W: f32 = 120.0;
/// Uniform vertical stride of one virtualized row in points (`[design]`, compact spacing #9956).
pub const ROW_STRIDE: f32 = 24.0;
/// Sticky header height in points.
pub const HEADER_HEIGHT: f32 = 24.0;
/// Width reserved for the viewport-pinned column picker button at the header's right edge.
pub const PICKER_WIDTH: f32 = 28.0;

/// INI section holding launcher view state (PascalCase keys matching `ModsSplit`, `BottomBar`).
pub const LAUNCHER_SECTION: &str = "Launcher";
/// Comma-separated list of visible column IDs in `[Launcher]`.
pub const MODS_COLS_KEY: &str = "ModsCols";
/// Comma-separated `id:width` pairs in `[Launcher]`.
pub const MODS_COL_WIDTHS_KEY: &str = "ModsColWidths";
/// Comma-separated column IDs defining display order in `[Launcher]`.
pub const MODS_COL_ORDER_KEY: &str = "ModsColOrder";

/// Known columns of the launcher's Mods table (including `#10194`'s `Compat` and M2 columns).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModCol {
    Name,
    Type,
    Tags,
    Conflicts,
    Compat,
    Flags,
    Version,
    Installed,
    Priority,
    Plugins,
}

/// Static metadata describing one [`ModCol`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColSpec {
    pub col: ModCol,
    pub id: &'static str,
    pub label: &'static str,
    pub default_visible: bool,
    pub required: bool,
    pub default_w: f32,
    pub min_w: f32,
    pub max_w: f32,
    pub sortable: bool,
}

/// Canonical column specifications in default display order.
pub const COL_SPECS: [ColSpec; 10] = [
    ColSpec {
        col: ModCol::Name,
        id: "name",
        label: "Mod",
        default_visible: true,
        required: true,
        default_w: 180.0,
        min_w: 80.0,
        max_w: 720.0,
        sortable: true,
    },
    ColSpec {
        col: ModCol::Type,
        id: "type",
        label: "Type",
        default_visible: true,
        required: false,
        default_w: 64.0,
        min_w: 56.0,
        max_w: 360.0,
        sortable: true,
    },
    ColSpec {
        col: ModCol::Tags,
        id: "tags",
        label: "Tags",
        default_visible: true,
        required: false,
        default_w: 56.0,
        min_w: 48.0,
        max_w: 360.0,
        sortable: true,
    },
    ColSpec {
        col: ModCol::Conflicts,
        id: "conflicts",
        label: "Conflicts",
        default_visible: true,
        required: false,
        default_w: 96.0,
        min_w: 64.0,
        max_w: 360.0,
        sortable: true,
    },
    ColSpec {
        col: ModCol::Compat,
        id: "compat",
        label: "Compat",
        default_visible: true,
        required: false,
        default_w: MOD_COL_COMPAT,
        min_w: 64.0,
        max_w: 360.0,
        sortable: true,
    },
    ColSpec {
        col: ModCol::Flags,
        id: "flags",
        label: "Flags",
        default_visible: true,
        required: false,
        default_w: 76.0,
        min_w: 52.0,
        max_w: 240.0,
        sortable: true,
    },
    ColSpec {
        col: ModCol::Version,
        id: "version",
        label: "Version",
        default_visible: true,
        required: false,
        default_w: 72.0,
        min_w: 52.0,
        max_w: 200.0,
        sortable: true,
    },
    ColSpec {
        col: ModCol::Installed,
        id: "installed",
        label: "Installed",
        default_visible: true,
        required: false,
        default_w: 84.0,
        min_w: 68.0,
        max_w: 180.0,
        sortable: true,
    },
    ColSpec {
        col: ModCol::Priority,
        id: "priority",
        label: "Priority",
        default_visible: true,
        required: false,
        default_w: 48.0,
        min_w: 42.0,
        max_w: 160.0,
        sortable: true,
    },
    ColSpec {
        col: ModCol::Plugins,
        id: "plugins",
        label: "Plugins",
        default_visible: true,
        required: false,
        default_w: 52.0,
        min_w: 44.0,
        max_w: 160.0,
        sortable: true,
    },
];

impl ModCol {
    /// Looks up a known column by its INI identifier (ASCII case-insensitive).
    pub fn from_id(id: &str) -> Option<Self> {
        let trimmed = id.trim();
        COL_SPECS.iter().find(|s| s.id.eq_ignore_ascii_case(trimmed)).map(|s| s.col)
    }

    /// Static specification for this column.
    pub fn spec(self) -> &'static ColSpec {
        COL_SPECS.iter().find(|s| s.col == self).expect("every ModCol has a COL_SPECS entry")
    }
}

/// View-only sort state for the Mods table. Never reorders canonical `mod_rows`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModSort {
    pub col: ModCol,
    pub desc: bool,
}

/// Drag-and-drop reordering is allowed only in canonical Priority ascending order (`[design]`).
pub fn allows_drag(sort: Option<ModSort>) -> bool {
    matches!(sort, None | Some(ModSort { col: ModCol::Priority, desc: false }))
}

/// Cycles sort state when a column header is clicked.
///
/// Clicking `Priority` from the default unsorted view goes straight to `Priority` descending
/// (since the default view is already `Priority` ascending). Clicking any other column goes
/// ascending -> descending -> unsorted (`None`).
pub fn cycle_sort(current: Option<ModSort>, col: ModCol) -> Option<ModSort> {
    if !col.spec().sortable {
        return current;
    }
    match current {
        Some(s) if s.col == col && !s.desc => Some(ModSort { col, desc: true }),
        Some(s) if s.col == col && s.desc => None,
        None if col == ModCol::Priority => Some(ModSort { col, desc: true }),
        _ => Some(ModSort { col, desc: false }),
    }
}

/// Strips line breaks and NUL bytes before handing a value to `fnv_install::ini_set`, which does
/// not sanitize control characters.
pub fn sanitize_ini_value(value: &str) -> String {
    value.chars().filter(|&c| c != '\r' && c != '\n' && c != '\0').collect()
}

/// Applies a batch of `(key, value)` pairs to `[Launcher]` in `ini_text`, preserving comments,
/// formatting of untouched lines, and all other sections/keys.
pub fn apply_launcher_keys(ini_text: &str, pairs: &[(&str, &str)]) -> String {
    let mut out = ini_text.to_string();
    for &(key, value) in pairs {
        let clean_key = sanitize_ini_value(key);
        let clean_val = sanitize_ini_value(value);
        out = ini_set(&out, LAUNCHER_SECTION, &clean_key, &clean_val);
    }
    out
}

/// Persisted column order, visibility, and widths plus session-local view-only sort state.
#[derive(Clone, Debug)]
pub struct ModTableState {
    order: Vec<ModCol>,
    visible: HashSet<ModCol>,
    widths: HashMap<ModCol, f32>,
    name_pinned: bool,
    unknown_order: Vec<String>,
    unknown_visible: Vec<String>,
    unknown_widths: Vec<(String, f32)>,
    /// Session-local sort state (intentionally not written to INI so restart lands on canonical
    /// Priority ascending with drag enabled).
    pub sort: Option<ModSort>,
    /// Session-local horizontal scroll offset synced between body and sticky header.
    pub scroll_x: f32,
}

impl Default for ModTableState {
    fn default() -> Self {
        let order = COL_SPECS.iter().map(|s| s.col).collect();
        let visible = COL_SPECS.iter().filter(|s| s.default_visible || s.required).map(|s| s.col).collect();
        let widths = COL_SPECS.iter().map(|s| (s.col, s.default_w)).collect();
        Self {
            order,
            visible,
            widths,
            name_pinned: false,
            unknown_order: Vec::new(),
            unknown_visible: Vec::new(),
            unknown_widths: Vec::new(),
            sort: None,
            scroll_x: 0.0,
        }
    }
}

fn clean_token(raw: &str) -> Option<String> {
    let s: String = raw
        .trim()
        .chars()
        .filter(|&c| c != '\r' && c != '\n' && c != '\0' && c != ',' && c != ':')
        .collect();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

impl ModTableState {
    /// Parses `[Launcher]` `ModsColOrder`, `ModsCols`, and `ModsColWidths` from `ini_text`.
    ///
    /// - Deduplicates column IDs.
    /// - Rejects `NaN`, infinite, zero, negative, and malformed width entries.
    /// - Clamps known column widths to `[spec.min_w, spec.max_w]`.
    /// - Preserves unknown future column IDs (e.g. M2 metadata columns) across round-trips.
    /// - Never lets `ModCol::Name` be hidden.
    /// - When `ModsColOrder` is present, any newly introduced known column absent from it is
    ///   appended to `order` and made visible if `default_visible`; if it was present in
    ///   `ModsColOrder` and omitted from `ModsCols`, it stays hidden.
    pub fn from_ini(ini_text: &str) -> Self {
        let mut state = Self::default();
        let raw_order = ini_get(ini_text, LAUNCHER_SECTION, MODS_COL_ORDER_KEY);
        let raw_cols = ini_get(ini_text, LAUNCHER_SECTION, MODS_COLS_KEY);
        let raw_widths = ini_get(ini_text, LAUNCHER_SECTION, MODS_COL_WIDTHS_KEY);

        let mut seen_in_order: HashSet<ModCol> = HashSet::new();
        let has_order = raw_order.is_some();
        if let Some(order_str) = raw_order.as_deref() {
            let mut parsed_order = Vec::new();
            let mut seen_unknown: HashSet<String> = HashSet::new();
            for tok in order_str.split(',') {
                let Some(clean) = clean_token(tok) else { continue };
                if let Some(col) = ModCol::from_id(&clean) {
                    if seen_in_order.insert(col) {
                        parsed_order.push(col);
                    }
                } else {
                    let lower = clean.to_ascii_lowercase();
                    if seen_unknown.insert(lower) {
                        state.unknown_order.push(clean);
                    }
                }
            }
            if !parsed_order.is_empty() {
                for spec in &COL_SPECS {
                    if !seen_in_order.contains(&spec.col) {
                        parsed_order.push(spec.col);
                    }
                }
                state.order = parsed_order;
            } else {
                // Corrupt/empty order value falls back to default ordering without hiding upgrades.
                seen_in_order.clear();
            }
        }

        if let Some(cols_str) = raw_cols.as_deref() {
            let mut parsed_visible: HashSet<ModCol> = HashSet::new();
            let mut seen_unknown: HashSet<String> = HashSet::new();
            let mut any_valid = false;
            for tok in cols_str.split(',') {
                let Some(clean) = clean_token(tok) else { continue };
                if let Some(col) = ModCol::from_id(&clean) {
                    parsed_visible.insert(col);
                    any_valid = true;
                } else {
                    let lower = clean.to_ascii_lowercase();
                    if seen_unknown.insert(lower) {
                        state.unknown_visible.push(clean);
                    }
                }
            }
            if any_valid {
                if has_order && !seen_in_order.is_empty() {
                    for spec in &COL_SPECS {
                        if !seen_in_order.contains(&spec.col) && spec.default_visible {
                            parsed_visible.insert(spec.col);
                        }
                    }
                }
                state.visible = parsed_visible;
            }
        }
        state.visible.insert(ModCol::Name);

        if let Some(widths_str) = raw_widths.as_deref() {
            let mut seen_unknown: HashSet<String> = HashSet::new();
            for entry in widths_str.split(',') {
                let Some((raw_id, raw_w)) = entry.split_once(':') else { continue };
                let Some(clean_id) = clean_token(raw_id) else { continue };
                let Ok(w) = raw_w.trim().parse::<f32>() else { continue };
                if !w.is_finite() || w <= 0.0 {
                    continue;
                }
                if let Some(col) = ModCol::from_id(&clean_id) {
                    let spec = col.spec();
                    state.widths.insert(col, w.clamp(spec.min_w, spec.max_w));
                    if col == ModCol::Name {
                        state.name_pinned = true;
                    }
                } else {
                    let lower = clean_id.to_ascii_lowercase();
                    if seen_unknown.insert(lower) {
                        state.unknown_widths.push((clean_id, w.clamp(16.0, 2000.0)));
                    }
                }
            }
        }

        state
    }

    /// Serializes current state into `(key, value)` pairs for [`apply_launcher_keys`].
    pub fn to_ini_pairs(&self) -> Vec<(&'static str, String)> {
        let mut order_ids: Vec<String> = self.order.iter().map(|c| c.spec().id.to_string()).collect();
        order_ids.extend(self.unknown_order.iter().cloned());

        let mut visible_ids: Vec<String> = self
            .order
            .iter()
            .filter(|c| self.visible.contains(c) || **c == ModCol::Name)
            .map(|c| c.spec().id.to_string())
            .collect();
        visible_ids.extend(self.unknown_visible.iter().cloned());

        let mut width_parts: Vec<String> = Vec::new();
        for &col in &self.order {
            if col == ModCol::Name && !self.name_pinned {
                continue;
            }
            if let Some(&w) = self.widths.get(&col) {
                let spec = col.spec();
                let clamped = if w.is_finite() && w > 0.0 { w.clamp(spec.min_w, spec.max_w) } else { spec.default_w };
                width_parts.push(format!("{}:{clamped:.0}", spec.id));
            }
        }
        for (id, w) in &self.unknown_widths {
            if w.is_finite() && *w > 0.0 {
                width_parts.push(format!("{id}:{:.0}", w.clamp(16.0, 2000.0)));
            }
        }

        vec![
            (MODS_COLS_KEY, sanitize_ini_value(&visible_ids.join(","))),
            (MODS_COL_WIDTHS_KEY, sanitize_ini_value(&width_parts.join(","))),
            (MODS_COL_ORDER_KEY, sanitize_ini_value(&order_ids.join(","))),
        ]
    }

    /// Full column order (always contains all known columns exactly once).
    pub fn order(&self) -> &[ModCol] {
        &self.order
    }

    /// Visible known columns in display order.
    pub fn visible_columns(&self) -> Vec<ModCol> {
        self.order.iter().copied().filter(|c| self.visible.contains(c) || *c == ModCol::Name).collect()
    }

    /// Whether `col` is currently visible (`Name` is always visible).
    pub fn is_visible(&self, col: ModCol) -> bool {
        col == ModCol::Name || self.visible.contains(&col)
    }

    /// Shows or hides `col`. Returns `false` if the request is ignored (e.g. hiding `Name`) or
    /// makes no change.
    pub fn set_visible(&mut self, col: ModCol, on: bool) -> bool {
        if col.spec().required && !on {
            return false;
        }
        if on {
            self.visible.insert(col)
        } else {
            self.visible.remove(&col)
        }
    }

    /// Configured width of `col`, clamped to `[spec.min_w, spec.max_w]`.
    pub fn width(&self, col: ModCol) -> f32 {
        let spec = col.spec();
        self.widths.get(&col).copied().filter(|w| w.is_finite() && *w > 0.0).unwrap_or(spec.default_w).clamp(spec.min_w, spec.max_w)
    }

    /// Updates `col`'s width, rejecting non-finite values and clamping to `[spec.min_w, spec.max_w]`.
    /// Returns whether the width changed.
    pub fn set_width(&mut self, col: ModCol, w: f32) -> bool {
        if !w.is_finite() {
            return false;
        }
        let spec = col.spec();
        let clamped = w.clamp(spec.min_w, spec.max_w);
        if col == ModCol::Name {
            self.name_pinned = true;
        }
        let prev = self.widths.insert(col, clamped);
        prev.is_none_or(|p| (p - clamped).abs() > 0.01)
    }

    /// Moves `col` to `to_index` within the known column order.
    pub fn move_column(&mut self, col: ModCol, to_index: usize) -> bool {
        let Some(from) = self.order.iter().position(|&c| c == col) else { return false };
        let target = to_index.min(self.order.len().saturating_sub(1));
        if from == target {
            return false;
        }
        let item = self.order.remove(from);
        self.order.insert(target, item);
        true
    }

    /// Resets known columns to default order, visibility, and widths (clearing `name_pinned` and
    /// `sort`). Unknown future column entries are preserved.
    pub fn reset(&mut self) {
        self.order = COL_SPECS.iter().map(|s| s.col).collect();
        self.visible = COL_SPECS.iter().filter(|s| s.default_visible || s.required).map(|s| s.col).collect();
        self.widths = COL_SPECS.iter().map(|s| (s.col, s.default_w)).collect();
        self.name_pinned = false;
        self.sort = None;
    }

    /// Leading gutter width before the first column (margins + grip + checkbox + gaps).
    fn leading_width() -> f32 {
        MOD_COL_MARGIN * 2.0 + MOD_COL_GRIP + MOD_COL_BOX + 2.0 * MOD_COL_GAP
    }

    /// Width of the `Name` column for a table viewport of `available_width` points.
    pub fn name_width(&self, available_width: f32) -> f32 {
        if self.name_pinned {
            return self.width(ModCol::Name);
        }
        let others: f32 = self
            .visible_columns()
            .into_iter()
            .filter(|&c| c != ModCol::Name)
            .map(|c| self.width(c) + MOD_COL_GAP)
            .sum();
        (available_width - Self::leading_width() - others).max(AUTO_NAME_MIN_W)
    }

    /// Visible `(ModCol, width)` pairs in display order for a viewport of `available_width` points.
    pub fn column_widths(&self, available_width: f32) -> Vec<(ModCol, f32)> {
        self.visible_columns()
            .into_iter()
            .map(|col| {
                let w = if col == ModCol::Name { self.name_width(available_width) } else { self.width(col) };
                (col, w)
            })
            .collect()
    }

    /// Total width required by the leading gutter and all visible columns.
    pub fn total_row_width(&self, available_width: f32) -> f32 {
        let cols = self.column_widths(available_width);
        let sum: f32 = cols.iter().map(|(_, w)| *w).sum();
        let gaps = cols.len().saturating_sub(1) as f32 * MOD_COL_GAP;
        Self::leading_width() + sum + gaps
    }
}

/// Precomputed per-row metadata for O(1) cell rendering and sorting.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModRowSummary {
    /// 0-based non-separator ordinal (`None` for separators).
    pub priority: Option<usize>,
    /// Number of non-separator rows under this separator before the next separator (`0` for mods).
    pub separator_group_count: usize,
    /// Pre-joined tag string for display and search.
    pub joined_tags: String,
    /// Whether the mod's folder is missing on disk.
    pub missing_folder: bool,
    /// Folder classification label (pluggable slot for `modlist::folder_kind` / `#10194`).
    pub folder_kind: &'static str,
    /// Conflict summary `(wins, losses)` (pluggable slot for `#10194`).
    pub clash_counts: (usize, usize),
    /// Severity rank from `CompatStatus::severity_rank()` (`0` = Out of scope, `9` = Untested).
    pub compat_rank: u8,
    /// Short Compat cell badge text (`"Out of scope"`, `"Missing (2)"`, `"Untested"`, …).
    pub compat_badge: String,
    /// Extra Compat text searchable from the filter bar (summary + DLL names + missing functions).
    pub compat_search_text: String,
    /// Compact space-separated flag tokens (`"Plug BSA DLL"`).
    pub flags_text: String,
    /// Tooltip lines detailing each active flag token.
    pub flags_detail: Vec<String>,
    /// Normalized version string for display and sorting.
    pub version: String,
    /// Unmodified version string from `meta.ini`.
    pub version_raw: String,
    /// Recorded `newestVersion` from `meta.ini` (offline only).
    pub newest_version: String,
    /// Short install date (`"YYYY-MM-DD"`).
    pub installed: String,
    /// Sortable install timestamp string (`"YYYY-MM-DD-HHMMSS"`).
    pub installed_sort: String,
    /// Plugin count inside this mod folder.
    pub plugin_count: usize,
}

/// O(N) precomputed cache complementing off-thread scan and compat caches.
#[derive(Clone, Debug, Default)]
pub struct ModRowCache {
    pub rows: Vec<ModRowSummary>,
}

/// Input record returned by [`ModRowCache::rebuild`]'s lookup callback.
#[derive(Clone, Debug, Default)]
pub struct RowCacheInput {
    pub joined_tags: String,
    pub missing_folder: bool,
    pub folder_kind: &'static str,
    pub clash_counts: (usize, usize),
    pub compat_rank: u8,
    pub compat_badge: String,
    pub compat_search_text: String,
    pub flags_text: String,
    pub flags_detail: Vec<String>,
    pub version: String,
    pub version_raw: String,
    pub newest_version: String,
    pub installed: String,
    pub installed_sort: String,
    pub plugin_count: usize,
}

impl ModRowCache {
    /// Rebuilds the cache in a single O(N) pass over `rows`.
    pub fn rebuild(rows: &[ModLine], mut lookup: impl FnMut(usize, &ModLine) -> RowCacheInput) -> Self {
        let mut summaries = Vec::with_capacity(rows.len());
        let mut next_priority = 0usize;
        let mut active_sep: Option<usize> = None;

        for (i, row) in rows.iter().enumerate() {
            if row.separator {
                active_sep = Some(i);
                summaries.push(ModRowSummary {
                    compat_rank: nvf_settings_layout::mod_runtime::CompatStatus::Untested.severity_rank(),
                    ..ModRowSummary::default()
                });
            } else {
                let input = lookup(i, row);
                if let Some(sep_idx) = active_sep {
                    summaries[sep_idx].separator_group_count += 1;
                }
                summaries.push(ModRowSummary {
                    priority: Some(next_priority),
                    separator_group_count: 0,
                    joined_tags: input.joined_tags,
                    missing_folder: input.missing_folder,
                    folder_kind: input.folder_kind,
                    clash_counts: input.clash_counts,
                    compat_rank: input.compat_rank,
                    compat_badge: input.compat_badge,
                    compat_search_text: input.compat_search_text,
                    flags_text: input.flags_text,
                    flags_detail: input.flags_detail,
                    version: input.version,
                    version_raw: input.version_raw,
                    newest_version: input.newest_version,
                    installed: input.installed,
                    installed_sort: input.installed_sort,
                    plugin_count: input.plugin_count,
                });
                next_priority += 1;
            }
        }

        Self { rows: summaries }
    }
}

/// Single O(N) pass computing visible canonical indices.
///
/// When `ignore_folds` is `false`, a non-separator row is skipped whenever the most recent
/// separator above it has `collapsed == true`, matching `app::folded_below` 1:1.
pub fn visible_indices(rows: &[ModLine], ignore_folds: bool, mut matches: impl FnMut(usize, &ModLine) -> bool) -> Vec<usize> {
    let mut out = Vec::with_capacity(rows.len());
    let mut folded = false;
    for (i, row) in rows.iter().enumerate() {
        if row.separator {
            folded = row.collapsed;
            if matches(i, row) {
                out.push(i);
            }
        } else if (ignore_folds || !folded) && matches(i, row) {
            out.push(i);
        }
    }
    out
}

fn cmp_ascii_ci(a: &str, b: &str) -> Ordering {
    let mut ia = a.bytes().map(|c| c.to_ascii_lowercase());
    let mut ib = b.bytes().map(|c| c.to_ascii_lowercase());
    loop {
        match (ia.next(), ib.next()) {
            (Some(x), Some(y)) => match x.cmp(&y) {
                Ordering::Equal => continue,
                ord => return ord,
            },
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (None, None) => return Ordering::Equal,
        }
    }
}

/// Compares version strings with natural numeric segment order (`"1.2" < "1.10"`,
/// `"2.0" < "13.04"`). Empty strings sort after non-empty values in ascending order.
fn cmp_version(a: &str, b: &str) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        (false, false) => {}
    }
    let mut ia = a.split(['.', '-', '_']);
    let mut ib = b.split(['.', '-', '_']);
    loop {
        match (ia.next(), ib.next()) {
            (Some(sa), Some(sb)) => {
                let ord = match (sa.parse::<u64>(), sb.parse::<u64>()) {
                    (Ok(na), Ok(nb)) => na.cmp(&nb),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => cmp_ascii_ci(sa, sb),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (None, None) => return cmp_ascii_ci(a, b),
        }
    }
}

fn compare_rows(a: usize, b: usize, rows: &[ModLine], cache: &ModRowCache, sort: ModSort) -> Ordering {
    let sa = cache.rows.get(a);
    let sb = cache.rows.get(b);
    let ord = match sort.col {
        ModCol::Name => cmp_ascii_ci(&rows[a].name, &rows[b].name),
        ModCol::Type => cmp_ascii_ci(sa.map_or("", |s| s.folder_kind), sb.map_or("", |s| s.folder_kind)),
        ModCol::Tags => cmp_ascii_ci(sa.map_or("", |s| s.joined_tags.as_str()), sb.map_or("", |s| s.joined_tags.as_str())),
        ModCol::Conflicts => {
            let ca = sa.map_or((0, 0), |s| s.clash_counts);
            let cb = sb.map_or((0, 0), |s| s.clash_counts);
            (ca.0 + ca.1, ca.1, ca.0).cmp(&(cb.0 + cb.1, cb.1, cb.0))
        }
        ModCol::Compat => {
            let untested = nvf_settings_layout::mod_runtime::CompatStatus::Untested.severity_rank();
            let ra = sa.map_or(untested, |s| s.compat_rank);
            let rb = sb.map_or(untested, |s| s.compat_rank);
            ra.cmp(&rb).then_with(|| cmp_ascii_ci(sa.map_or("", |s| s.compat_badge.as_str()), sb.map_or("", |s| s.compat_badge.as_str())))
        }
        ModCol::Flags => cmp_ascii_ci(sa.map_or("", |s| s.flags_text.as_str()), sb.map_or("", |s| s.flags_text.as_str())),
        ModCol::Version => cmp_version(sa.map_or("", |s| s.version.as_str()), sb.map_or("", |s| s.version.as_str())),
        ModCol::Installed => cmp_ascii_ci(sa.map_or("", |s| s.installed_sort.as_str()), sb.map_or("", |s| s.installed_sort.as_str())),
        ModCol::Priority => sa.and_then(|s| s.priority).cmp(&sb.and_then(|s| s.priority)),
        ModCol::Plugins => sa.map_or(0, |s| s.plugin_count).cmp(&sb.map_or(0, |s| s.plugin_count)),
    };
    let ord = if sort.desc { ord.reverse() } else { ord };
    ord.then_with(|| a.cmp(&b))
}

/// Computes the display order of canonical row indices without ever mutating `rows`.
///
/// - When [`allows_drag`] is `true`, returns `visible` verbatim (preserving separators).
/// - Otherwise hides separators and stably sorts non-separator indices by `sort`.
pub fn display_order(rows: &[ModLine], cache: &ModRowCache, visible: &[usize], sort: Option<ModSort>) -> Vec<usize> {
    let Some(active) = sort.filter(|_| !allows_drag(sort)) else {
        return visible.to_vec();
    };
    let mut indices: Vec<usize> = visible.iter().copied().filter(|&i| rows.get(i).is_some_and(|r| !r.separator)).collect();
    indices.sort_by(|&a, &b| compare_rows(a, b, rows, cache, active));
    indices
}

/// Non-separator mod names in display order for `crate::mod_select::ModSelection::click`, ensuring
/// `Shift+click` spans the full virtualized list even when the anchor is scrolled off-screen.
pub fn visible_mod_names<'a>(rows: &'a [ModLine], display_indices: &[usize]) -> Vec<&'a str> {
    display_indices
        .iter()
        .filter_map(|&i| rows.get(i).filter(|r| !r.separator).map(|r| r.name.as_str()))
        .collect()
}

/// Vertical scroll offset that centers row `visible_pos` inside a viewport of `viewport_h` points.
pub fn jump_scroll_y(visible_pos: usize, stride: f32, viewport_h: f32) -> f32 {
    if !stride.is_finite() || stride <= 0.0 {
        return 0.0;
    }
    let row_center = (visible_pos as f32 + 0.5) * stride;
    let vh = if viewport_h.is_finite() && viewport_h > 0.0 { viewport_h } else { 0.0 };
    (row_center - vh * 0.5).max(0.0)
}

/// Maps a pointer `y` coordinate inside the virtualized list back to a canonical insertion gap
/// (`0..=total_rows`) suitable for `move_group` / `modlist::move_rows`.
pub fn drag_gap_to_canonical(display_indices: &[usize], total_rows: usize, pointer_y: f32, content_top: f32, stride: f32) -> usize {
    if display_indices.is_empty() || !stride.is_finite() || stride <= 0.0 {
        return total_rows;
    }
    let raw_slot = ((pointer_y - content_top) / stride + 0.5).floor();
    let slot = if raw_slot.is_finite() && raw_slot > 0.0 {
        (raw_slot as usize).min(display_indices.len())
    } else {
        0
    };
    if slot >= display_indices.len() {
        total_rows
    } else {
        display_indices[slot].min(total_rows)
    }
}

/// Actions emitted by [`render_virtual_table`] for the host page to persist or apply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TableAction {
    SortChanged(Option<ModSort>),
    Persist,
    Reset,
}

/// Layout and interaction report returned by [`render_virtual_table`].
#[derive(Clone, Debug)]
pub struct TableRenderOut {
    pub actions: Vec<TableAction>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub rendered_range: Range<usize>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub picker_rect: Rect,
    /// Viewport rect of the scrollable body, used to clip drag-and-drop insertion indicators.
    pub body_rect: Rect,
}

/// Renders a sticky header with clickable sort titles, drag-to-resize edges (persisting only on
/// `drag_stopped()`), and a viewport-pinned column picker button, above a virtualized
/// `egui::ScrollArea::both().show_rows` body with uniform stride [`ROW_STRIDE`] and synchronized
/// horizontal scrolling.
pub fn render_virtual_table(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    state: &mut ModTableState,
    display_indices: &[usize],
    jump_to_visible_pos: Option<usize>,
    mut draw_row: impl FnMut(&mut egui::Ui, usize, usize, &[(ModCol, f32)]),
) -> TableRenderOut {
    let mut actions = Vec::new();
    let available_w = ui.available_width().max(PICKER_WIDTH);
    // Reserve the picker in the scroll extent too, so the last header can
    // scroll fully into view at narrow widths.
    let columns_w = available_w - PICKER_WIDTH;
    let col_widths = state.column_widths(columns_w);
    let content_w = state.total_row_width(columns_w).max(columns_w) + PICKER_WIDTH;
    let max_scroll_x = (content_w - available_w).max(0.0);
    let scroll_x = if state.scroll_x.is_finite() { state.scroll_x.clamp(0.0, max_scroll_x) } else { 0.0 };

    // Sticky header bar pinned above the scroll area.
    let (header_rect, header_resp) = ui.allocate_exact_size(Vec2::new(available_w, HEADER_HEIGHT), Sense::click());
    let picker_left = (header_rect.right() - PICKER_WIDTH).max(header_rect.left());
    let picker_rect = Rect::from_min_max(egui::pos2(picker_left, header_rect.top()), header_rect.max);
    let header_cols_rect = Rect::from_min_max(header_rect.min, egui::pos2(picker_left, header_rect.bottom()));

    let header_fill = ui.visuals().faint_bg_color;
    ui.painter().rect_filled(header_rect, 0.0, header_fill);

    // Draw header cells shifted by `-scroll_x`, clipped left of the pinned picker button.
    {
        let mut cols_ui = ui.new_child(UiBuilder::new().max_rect(header_cols_rect));
        cols_ui.set_clip_rect(header_cols_rect.intersect(cols_ui.clip_rect()));
        cols_ui.spacing_mut().item_spacing.x = 0.0;
        let mut x = header_cols_rect.left() - scroll_x + MOD_COL_MARGIN + MOD_COL_GRIP + MOD_COL_BOX + 2.0 * MOD_COL_GAP;

        for &(col, w) in &col_widths {
            let cell_rect = Rect::from_min_size(egui::pos2(x, header_cols_rect.top()), Vec2::new(w, HEADER_HEIGHT));
            let visible_cell = cell_rect.intersect(header_cols_rect);
            if visible_cell.is_positive() {
                let spec = col.spec();
                let arrow = match state.sort {
                    Some(s) if s.col == col && s.desc => " v",
                    Some(s) if s.col == col => " ^",
                    _ => "",
                };
                let title = format!("{}{arrow}", spec.label);
                let cell_resp = cols_ui.interact(visible_cell, cols_ui.scope_id().with(("mod-hdr", spec.id)), Sense::click());
                cell_resp.context_menu(|ui| {
                    column_picker_contents(ui, state, &mut actions);
                });
                if cell_resp.clicked() {
                    let next = cycle_sort(state.sort, col);
                    if next != state.sort {
                        state.sort = next;
                        actions.push(TableAction::SortChanged(next));
                    }
                }
                {
                    let mut cell_ui = cols_ui.new_child(
                        UiBuilder::new()
                            .max_rect(cell_rect)
                            .layout(Layout::left_to_right(Align::Center)),
                    );
                    cell_ui.set_clip_rect(visible_cell.intersect(cell_ui.clip_rect()));
                    cell_ui.add(egui::Label::new(RichText::new(title).small().strong()).truncate());
                }

                // Right-edge resize handle: updates live width; persists only on drag_stopped().
                let grip_rect = Rect::from_min_size(egui::pos2(cell_rect.right() - 3.0, cell_rect.top()), Vec2::new(6.0, HEADER_HEIGHT))
                    .intersect(header_cols_rect);
                if grip_rect.is_positive() {
                    let grip_resp = cols_ui.interact(grip_rect, cols_ui.scope_id().with(("mod-hdr-resize", spec.id)), Sense::drag());
                    if grip_resp.hovered() || grip_resp.dragged() {
                        cols_ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                        cols_ui.painter().vline(cell_rect.right(), cell_rect.y_range(), Stroke::new(1.0, crate::theme::p().weak));
                    }
                    if grip_resp.dragged() {
                        let next_w = w + grip_resp.drag_delta().x;
                        state.set_width(col, next_w);
                    }
                    if grip_resp.drag_stopped() {
                        actions.push(TableAction::Persist);
                    }
                }
            }

            x += w + MOD_COL_GAP;
        }
    }

    // Right-click header context menu mirrors the pinned picker button.
    header_resp.context_menu(|ui| {
        column_picker_contents(ui, state, &mut actions);
    });

    // Always-visible viewport-pinned column picker button at the right edge.
    {
        let mut picker_ui = ui.new_child(
            UiBuilder::new()
                .max_rect(picker_rect)
                .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
        );
        picker_ui.set_clip_rect(picker_rect.intersect(picker_ui.clip_rect()));
        picker_ui.spacing_mut().button_padding = Vec2::new(2.0, 1.0);
        picker_ui.spacing_mut().interact_size = Vec2::new(PICKER_WIDTH, HEADER_HEIGHT);
        crate::theme::menu_button(&mut picker_ui, RichText::new("…").small(), |ui| {
            column_picker_contents(ui, state, &mut actions);
        });
    }

    ui.separator();

    let viewport_h = ui.available_height().max(ROW_STRIDE);
    let mut scroll = egui::ScrollArea::both().id_salt(id_salt).max_width(available_w).auto_shrink([false, false]);
    if let Some(target_pos) = jump_to_visible_pos {
        scroll = scroll.vertical_scroll_offset(jump_scroll_y(target_pos, ROW_STRIDE, viewport_h));
    }

    let mut rendered_range = 0..0;
    let mut body_rect = Rect::NOTHING;
    ui.scope(|ui| {
        // Set zero vertical spacing *before* `show_rows` so egui's row_height_with_spacing matches
        // `ROW_STRIDE` exactly (otherwise `jump_scroll_y` drifts by `row * item_spacing.y`).
        ui.spacing_mut().item_spacing.y = 0.0;
        let scroll_style = &mut ui.spacing_mut().scroll;
        scroll_style.dormant_handle_opacity = scroll_style.dormant_handle_opacity.max(0.45);
        scroll_style.dormant_background_opacity = scroll_style.dormant_background_opacity.max(0.15);
        scroll_style.floating_width = scroll_style.floating_width.max(4.0);
        let out = scroll.show_rows(ui, ROW_STRIDE, display_indices.len(), |ui, row_range| {
            rendered_range = row_range.clone();
            for display_pos in row_range {
                let canonical_idx = display_indices[display_pos];
                let (row_rect, _) = ui.allocate_exact_size(Vec2::new(content_w, ROW_STRIDE), Sense::hover());
                let mut row_ui = ui.new_child(
                    UiBuilder::new()
                        .max_rect(row_rect)
                        .layout(Layout::left_to_right(Align::Center)),
                );
                row_ui.set_clip_rect(row_rect.intersect(row_ui.clip_rect()));
                draw_row(&mut row_ui, display_pos, canonical_idx, &col_widths);
            }
        });
        body_rect = out.inner_rect;
        let next_scroll_x = out.state.clamped_offset().x;
        if (next_scroll_x - scroll_x).abs() > 0.5 {
            ui.ctx().request_repaint();
        }
        state.scroll_x = next_scroll_x;
    });

    TableRenderOut {
        actions,
        rendered_range,
        picker_rect,
        body_rect,
    }
}

fn column_picker_contents(ui: &mut egui::Ui, state: &mut ModTableState, actions: &mut Vec<TableAction>) {
    ui.set_min_width(176.0);
    let order = state.order().to_vec();
    let total = order.len();
    for (idx, col) in order.into_iter().enumerate() {
        let spec = col.spec();
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if ui
                    .add_enabled(idx + 1 < total, crate::theme::button(crate::theme::Kind::Regular, ">"))
                    .on_hover_text("Move column right")
                    .clicked()
                    && state.move_column(col, idx + 1)
                {
                    actions.push(TableAction::Persist);
                }
                if ui
                    .add_enabled(idx > 0, crate::theme::button(crate::theme::Kind::Regular, "<"))
                    .on_hover_text("Move column left")
                    .clicked()
                    && state.move_column(col, idx - 1)
                {
                    actions.push(TableAction::Persist);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if spec.required {
                        let mut locked_on = true;
                        ui.add_enabled(false, egui::Checkbox::new(&mut locked_on, spec.label))
                            .on_disabled_hover_text("Required column.");
                    } else {
                        let mut on = state.is_visible(col);
                        if ui.checkbox(&mut on, spec.label).changed() && state.set_visible(col, on) {
                            actions.push(TableAction::Persist);
                        }
                    }
                });
            });
        });
    }
    ui.separator();
    if ui.add(crate::theme::button(crate::theme::Kind::Regular, "Reset columns")).clicked() {
        state.reset();
        actions.push(TableAction::Reset);
        ui.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mod_select::{ClickKind, ModSelection};

    fn sample_rows() -> Vec<ModLine> {
        vec![
            ModLine::divider("Core"),
            ModLine::module("Zeta", true),
            ModLine::module("Alpha", false),
            {
                let mut sep = ModLine::divider("Visuals");
                sep.collapsed = true;
                sep
            },
            ModLine::module("Beta", true),
            ModLine::module("Gamma", true),
        ]
    }

    fn sample_cache(rows: &[ModLine]) -> ModRowCache {
        use nvf_settings_layout::mod_runtime::CompatStatus;
        ModRowCache::rebuild(rows, |_, row| match row.name.as_str() {
            "Zeta" => RowCacheInput {
                joined_tags: "ui, core".into(),
                folder_kind: "Textures",
                clash_counts: (2, 1),
                compat_rank: CompatStatus::Verified.severity_rank(),
                compat_badge: "Verified".into(),
                compat_search_text: "ok".into(),
                flags_text: "Plug BSA".into(),
                version: "1.10".into(),
                installed: "2026-12-20".into(),
                installed_sort: "2026-12-20-120000".into(),
                plugin_count: 1,
                ..RowCacheInput::default()
            },
            "Alpha" => RowCacheInput {
                joined_tags: "patch".into(),
                missing_folder: true,
                folder_kind: "Meshes",
                clash_counts: (0, 3),
                compat_rank: CompatStatus::Partial.severity_rank(),
                compat_badge: "Partial (DLL)".into(),
                compat_search_text: "warn".into(),
                flags_text: "DLL".into(),
                version: "1.2".into(),
                installed: "2026-12-10".into(),
                installed_sort: "2026-12-10-080000".into(),
                plugin_count: 0,
                ..RowCacheInput::default()
            },
            "Beta" => RowCacheInput {
                joined_tags: "enb".into(),
                folder_kind: "Audio",
                clash_counts: (1, 0),
                compat_rank: CompatStatus::OutOfScope.severity_rank(),
                compat_badge: "Out of scope".into(),
                compat_search_text: "d3d9".into(),
                flags_text: "Plug INI".into(),
                version: "13.04".into(),
                installed: "2026-12-30".into(),
                installed_sort: "2026-12-30-235959".into(),
                plugin_count: 2,
                ..RowCacheInput::default()
            },
            "Gamma" => RowCacheInput {
                joined_tags: "ui".into(),
                folder_kind: "Meshes",
                clash_counts: (0, 0),
                compat_rank: CompatStatus::Untested.severity_rank(),
                compat_badge: "Untested".into(),
                flags_text: "BSA".into(),
                version: "2.0".into(),
                installed: "2026-12-01".into(),
                installed_sort: "2026-12-01-010000".into(),
                plugin_count: 1,
                ..RowCacheInput::default()
            },
            _ => RowCacheInput {
                compat_rank: CompatStatus::Untested.severity_rank(),
                ..RowCacheInput::default()
            },
        })
    }

    #[test]
    fn compat_column_sorts_by_severity_rank_then_badge() {
        let rows = sample_rows();
        let cache = sample_cache(&rows);
        let vis = visible_indices(&rows, true, |_, _| true);
        let order = display_order(&rows, &cache, &vis, Some(ModSort { col: ModCol::Compat, desc: false }));
        // Beta (0 Out of scope), Alpha (2 Partial), Zeta (8 Verified), Gamma (9 Untested)
        assert_eq!(order, vec![4, 2, 1, 5]);
        let rev = display_order(&rows, &cache, &vis, Some(ModSort { col: ModCol::Compat, desc: true }));
        assert_eq!(rev, vec![5, 1, 2, 4]);
    }

    #[test]
    fn default_visible_columns_include_all_ten_with_priority_at_right_and_reorder_persists() {
        let mut st = ModTableState::default();
        assert_eq!(
            st.visible_columns(),
            vec![
                ModCol::Name,
                ModCol::Type,
                ModCol::Tags,
                ModCol::Conflicts,
                ModCol::Compat,
                ModCol::Flags,
                ModCol::Version,
                ModCol::Installed,
                ModCol::Priority,
                ModCol::Plugins,
            ]
        );
        assert!(st.move_column(ModCol::Priority, 1));
        assert_eq!(st.order()[1], ModCol::Priority);
        let owned = st.to_ini_pairs();
        let borrowed: Vec<(&str, &str)> = owned.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let saved = apply_launcher_keys("[Launcher]\n", &borrowed);
        let reloaded = ModTableState::from_ini(&saved);
        assert_eq!(reloaded.order()[1], ModCol::Priority);
        assert!(reloaded.is_visible(ModCol::Priority));
        assert!(reloaded.is_visible(ModCol::Plugins));
    }

    #[test]
    fn ini_roundtrip_preserves_order_visibility_widths_and_comments() {
        let base = "; keep comment\n[Other]\nFoo=bar\n\n[Launcher]\nModsSplit=55\n";
        let mut st = ModTableState::default();
        assert!(st.move_column(ModCol::Compat, 1));
        assert!(st.set_visible(ModCol::Priority, false));
        assert!(st.set_visible(ModCol::Priority, true));
        assert!(st.set_visible(ModCol::Tags, false));
        assert!(st.set_visible(ModCol::Plugins, false));
        assert!(st.set_width(ModCol::Compat, 148.0));
        assert!(st.set_width(ModCol::Priority, 64.0));

        let owned = st.to_ini_pairs();
        let borrowed: Vec<(&str, &str)> = owned.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let saved = apply_launcher_keys(base, &borrowed);

        assert!(saved.contains("; keep comment"));
        assert!(saved.contains("[Other]\nFoo=bar"));
        assert!(saved.contains("ModsSplit=55"));

        let loaded = ModTableState::from_ini(&saved);
        assert_eq!(loaded.order(), st.order());
        assert_eq!(loaded.visible_columns(), st.visible_columns());
        assert_eq!(loaded.width(ModCol::Compat), 148.0);
        assert_eq!(loaded.width(ModCol::Priority), 64.0);
        assert!(!loaded.is_visible(ModCol::Tags));
        assert!(!loaded.is_visible(ModCol::Plugins));
        assert!(loaded.is_visible(ModCol::Priority));
        assert_eq!(loaded.sort, None);
    }

    #[test]
    fn ini_parser_clamps_corrupt_nan_negative_duplicate_and_newline_inputs() {
        let ini = concat!(
            "[Launcher]\n",
            "ModsColOrder=name,name,compat,BOGUS,type,tags,conflicts,priority,plugins\n",
            "ModsCols=name,name,compat,tags\n",
            "ModsColWidths=name:NaN,type:-10,tags:inf,conflicts:99999,compat:12,priority:0,plugins:abc\n",
        );
        let mut st = ModTableState::from_ini(ini);

        assert_eq!(st.order().len(), COL_SPECS.len());
        assert_eq!(st.order()[0], ModCol::Name);
        assert_eq!(st.order()[1], ModCol::Compat);
        assert_eq!(st.width(ModCol::Name), ModCol::Name.spec().default_w);
        assert_eq!(st.width(ModCol::Type), ModCol::Type.spec().default_w);
        assert_eq!(st.width(ModCol::Tags), ModCol::Tags.spec().default_w);
        assert_eq!(st.width(ModCol::Conflicts), ModCol::Conflicts.spec().max_w);
        assert_eq!(st.width(ModCol::Compat), ModCol::Compat.spec().min_w);
        assert_eq!(st.width(ModCol::Priority), ModCol::Priority.spec().default_w);
        assert_eq!(st.width(ModCol::Plugins), ModCol::Plugins.spec().default_w);

        assert!(!st.set_width(ModCol::Tags, f32::NAN));
        assert!(!st.set_width(ModCol::Tags, f32::INFINITY));
        assert!(st.set_width(ModCol::Tags, -5.0));
        assert_eq!(st.width(ModCol::Tags), ModCol::Tags.spec().min_w);
        assert!(!st.set_width(ModCol::Tags, 0.0));
        assert_eq!(st.width(ModCol::Tags), ModCol::Tags.spec().min_w);

        assert_eq!(sanitize_ini_value("a\r\nb\0c"), "abc");
        let injected = apply_launcher_keys("[Launcher]\nModsSplit=55\n", &[(MODS_COLS_KEY, "name\n[Evil]\nX=1")]);
        assert!(!injected.contains("\n[Evil]"));
        assert_eq!(ini_get(&injected, "Evil", "X"), None);
        assert_eq!(ini_get(&injected, LAUNCHER_SECTION, MODS_COLS_KEY).as_deref(), Some("name[Evil]X=1"));
    }

    #[test]
    fn name_column_cannot_be_hidden_via_api_or_ini() {
        let mut st = ModTableState::default();
        assert!(!st.set_visible(ModCol::Name, false));
        assert!(st.is_visible(ModCol::Name));

        let ini = "[Launcher]\nModsCols=type,tags\n";
        let loaded = ModTableState::from_ini(ini);
        assert!(loaded.is_visible(ModCol::Name));
        assert!(loaded.visible_columns().contains(&ModCol::Name));
    }

    #[test]
    fn unknown_future_columns_preserved_across_roundtrip_and_ignored_on_render() {
        let ini = concat!(
            "[Launcher]\n",
            "ModsColOrder=name,author,type,category,tags,conflicts,compat,flags,version,installed,priority,plugins\n",
            "ModsCols=name,author,type,conflicts,compat\n",
            "ModsColWidths=author:112,category:95,compat:110\n",
        );
        let st = ModTableState::from_ini(ini);
        // Only known columns are returned for rendering.
        assert_eq!(
            st.visible_columns(),
            vec![ModCol::Name, ModCol::Type, ModCol::Conflicts, ModCol::Compat]
        );

        let pairs = st.to_ini_pairs();
        let borrowed: Vec<(&str, &str)> = pairs.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let saved = apply_launcher_keys("", &borrowed);
        assert!(ini_get(&saved, LAUNCHER_SECTION, MODS_COL_ORDER_KEY).unwrap().contains("author"));
        assert!(ini_get(&saved, LAUNCHER_SECTION, MODS_COL_ORDER_KEY).unwrap().contains("category"));
        assert!(ini_get(&saved, LAUNCHER_SECTION, MODS_COLS_KEY).unwrap().contains("author"));
        assert!(ini_get(&saved, LAUNCHER_SECTION, MODS_COL_WIDTHS_KEY).unwrap().contains("author:112"));
        assert!(ini_get(&saved, LAUNCHER_SECTION, MODS_COL_WIDTHS_KEY).unwrap().contains("category:95"));
    }

    #[test]
    fn new_default_visible_column_appended_on_upgrade_but_explicit_hide_respected() {
        // Older INI written before `compat`/`flags`/`version`/`installed` existed: appended & shown.
        let older_ini = concat!(
            "[Launcher]\n",
            "ModsColOrder=name,type,tags,conflicts,priority,plugins\n",
            "ModsCols=name,type,tags,conflicts\n",
        );
        let upgraded = ModTableState::from_ini(older_ini);
        assert!(upgraded.is_visible(ModCol::Compat));
        assert!(upgraded.is_visible(ModCol::Flags));
        assert!(upgraded.is_visible(ModCol::Version));
        assert!(upgraded.is_visible(ModCol::Installed));
        assert_eq!(
            &upgraded.order()[upgraded.order().len() - 4..],
            &[ModCol::Compat, ModCol::Flags, ModCol::Version, ModCol::Installed]
        );

        // Newer INI where user explicitly hid `compat`: present in ModsColOrder, absent from ModsCols.
        let hidden_ini = concat!(
            "[Launcher]\n",
            "ModsColOrder=name,type,tags,conflicts,compat,flags,version,installed,priority,plugins\n",
            "ModsCols=name,type,tags,conflicts\n",
        );
        let hidden = ModTableState::from_ini(hidden_ini);
        assert!(!hidden.is_visible(ModCol::Compat));
        assert!(!hidden.is_visible(ModCol::Flags));
        assert!(!hidden.is_visible(ModCol::Version));
        assert!(!hidden.is_visible(ModCol::Installed));
    }

    #[test]
    fn version_flags_and_installed_columns_sort_naturally() {
        let rows = sample_rows();
        let cache = sample_cache(&rows);
        let vis = visible_indices(&rows, true, |_, _| true);
        // Alpha (1.2), Zeta (1.10), Gamma (2.0), Beta (13.04)
        assert_eq!(display_order(&rows, &cache, &vis, Some(ModSort { col: ModCol::Version, desc: false })), vec![2, 1, 5, 4]);
        // Gamma (BSA), Alpha (DLL), Zeta (Plug BSA), Beta (Plug INI)
        assert_eq!(display_order(&rows, &cache, &vis, Some(ModSort { col: ModCol::Flags, desc: false })), vec![5, 2, 1, 4]);
        // Gamma (12-01), Alpha (12-10), Zeta (12-20), Beta (12-30)
        assert_eq!(display_order(&rows, &cache, &vis, Some(ModSort { col: ModCol::Installed, desc: false })), vec![5, 2, 1, 4]);
    }

    #[test]
    fn apply_launcher_keys_batches_updates_without_dropping_other_sections_or_keys() {
        let ini = "; top\n[Game]\nPath=C:\\FNV\n[Launcher]\nExe=nvf.exe\nModsSplit=60\n";
        let updated = apply_launcher_keys(
            ini,
            &[
                (MODS_COLS_KEY, "name,type,compat"),
                (MODS_COL_WIDTHS_KEY, "compat:120"),
                (MODS_COL_ORDER_KEY, "name,type,compat,tags,conflicts,priority,plugins"),
            ],
        );
        assert!(updated.contains("; top"));
        assert_eq!(ini_get(&updated, "Game", "Path").as_deref(), Some("C:\\FNV"));
        assert_eq!(ini_get(&updated, LAUNCHER_SECTION, "Exe").as_deref(), Some("nvf.exe"));
        assert_eq!(ini_get(&updated, LAUNCHER_SECTION, "ModsSplit").as_deref(), Some("60"));
        assert_eq!(ini_get(&updated, LAUNCHER_SECTION, MODS_COLS_KEY).as_deref(), Some("name,type,compat"));
    }

    #[test]
    fn row_cache_matches_priority_and_separator_group_counts() {
        let rows = sample_rows();
        let cache = sample_cache(&rows);
        assert_eq!(cache.rows.len(), rows.len());
        assert_eq!(cache.rows[0].priority, None);
        assert_eq!(cache.rows[0].separator_group_count, 2);
        assert_eq!(cache.rows[1].priority, Some(0));
        assert_eq!(cache.rows[2].priority, Some(1));
        assert!(cache.rows[2].missing_folder);
        assert_eq!(cache.rows[3].priority, None);
        assert_eq!(cache.rows[3].separator_group_count, 2);
        assert_eq!(cache.rows[4].priority, Some(2));
        assert_eq!(cache.rows[5].priority, Some(3));
    }

    #[test]
    fn single_pass_visible_indices_matches_folded_below_semantics() {
        let rows = sample_rows();
        let vis = visible_indices(&rows, false, |_, _| true);
        // Collapsed separator "Visuals" stays visible, its children (4, 5) are folded out.
        assert_eq!(vis, vec![0, 1, 2, 3]);

        // Ignoring folds (e.g. active search) exposes children under collapsed separators.
        let vis_search = visible_indices(&rows, true, |_, _| true);
        assert_eq!(vis_search, vec![0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn view_only_sort_never_mutates_canonical_rows_hides_separators_and_disables_drag() {
        let rows = sample_rows();
        let snapshot = rows.clone();
        let cache = sample_cache(&rows);
        let vis = visible_indices(&rows, true, |_, _| true);

        assert!(allows_drag(None));
        assert!(allows_drag(Some(ModSort { col: ModCol::Priority, desc: false })));
        assert!(!allows_drag(Some(ModSort { col: ModCol::Priority, desc: true })));
        assert!(!allows_drag(Some(ModSort { col: ModCol::Name, desc: false })));

        assert_eq!(cycle_sort(None, ModCol::Priority), Some(ModSort { col: ModCol::Priority, desc: true }));
        assert_eq!(cycle_sort(Some(ModSort { col: ModCol::Priority, desc: true }), ModCol::Priority), None);
        assert_eq!(cycle_sort(None, ModCol::Name), Some(ModSort { col: ModCol::Name, desc: false }));
        assert_eq!(cycle_sort(Some(ModSort { col: ModCol::Name, desc: false }), ModCol::Name), Some(ModSort { col: ModCol::Name, desc: true }));
        assert_eq!(cycle_sort(Some(ModSort { col: ModCol::Name, desc: true }), ModCol::Name), None);

        let by_name = display_order(&rows, &cache, &vis, Some(ModSort { col: ModCol::Name, desc: false }));
        assert_eq!(by_name, vec![2, 4, 5, 1]); // Alpha, Beta, Gamma, Zeta; separators hidden
        assert_eq!(rows, snapshot);

        let by_conflicts_desc = display_order(&rows, &cache, &vis, Some(ModSort { col: ModCol::Conflicts, desc: true }));
        assert_eq!(by_conflicts_desc, vec![2, 1, 4, 5]); // (0,3), (2,1), (1,0), (0,0)
        assert_eq!(rows, snapshot);
    }

    #[test]
    fn shift_click_selection_spans_offscreen_rows_via_visible_mod_names() {
        let rows: Vec<ModLine> = (0..100)
            .flat_map(|i| {
                let mut v = Vec::new();
                if i % 25 == 0 {
                    v.push(ModLine::divider(format!("Group {i}")));
                }
                v.push(ModLine::module(format!("Mod_{i:03}"), true));
                v
            })
            .collect();
        let cache = ModRowCache::rebuild(&rows, |_, _| RowCacheInput {
            compat_rank: 8,
            ..RowCacheInput::default()
        });
        let vis = visible_indices(&rows, false, |_, _| true);
        let disp = display_order(&rows, &cache, &vis, None);
        let names = visible_mod_names(&rows, &disp);
        assert_eq!(names.len(), 100);

        let mut sel = ModSelection::default();
        sel.click(ClickKind::Plain, "Mod_005", &names);
        sel.click(ClickKind::Range, "Mod_090", &names);
        assert_eq!(sel.len(), 86);
        assert!(sel.contains("Mod_005"));
        assert!(sel.contains("Mod_050"));
        assert!(sel.contains("Mod_090"));
        assert!(!sel.contains("Mod_004"));
        assert!(!sel.contains("Mod_091"));
    }

    #[test]
    fn jump_scroll_y_centers_offscreen_row_and_clamps_at_zero() {
        assert_eq!(jump_scroll_y(0, ROW_STRIDE, 500.0), 0.0);
        assert_eq!(jump_scroll_y(2, ROW_STRIDE, 500.0), 0.0);
        let y = jump_scroll_y(1500, ROW_STRIDE, 600.0);
        let expected = (1500.5 * ROW_STRIDE) - 300.0;
        assert!((y - expected).abs() < 0.01);
        assert_eq!(jump_scroll_y(10, 0.0, 500.0), 0.0);
    }

    #[test]
    fn drag_gap_to_canonical_maps_start_middle_end_and_filtered_lists() {
        let disp = vec![1, 4, 6, 9];
        assert_eq!(drag_gap_to_canonical(&disp, 12, 0.0, 100.0, ROW_STRIDE), 1);
        assert_eq!(drag_gap_to_canonical(&disp, 12, 100.0, 100.0, ROW_STRIDE), 1);
        assert_eq!(drag_gap_to_canonical(&disp, 12, 100.0 + ROW_STRIDE, 100.0, ROW_STRIDE), 4);
        assert_eq!(drag_gap_to_canonical(&disp, 12, 100.0 + 3.0 * ROW_STRIDE, 100.0, ROW_STRIDE), 9);
        assert_eq!(drag_gap_to_canonical(&disp, 12, 100.0 + 10.0 * ROW_STRIDE, 100.0, ROW_STRIDE), 12);
        assert_eq!(drag_gap_to_canonical(&[], 12, 150.0, 100.0, ROW_STRIDE), 12);
    }

    #[test]
    fn headless_table_900x560_picker_reachable_without_horizontal_scroll() {
        let ctx = egui::Context::default();
        let mut st = ModTableState::default();
        // Make all columns visible so default widths (~566+ pt) exceed the 357 pt pane.
        st.set_visible(ModCol::Priority, true);
        st.set_visible(ModCol::Plugins, true);
        st.scroll_x = 120.0;
        let disp: Vec<usize> = (0..20).collect();
        let pane_rect = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(357.0, 420.0));
        let mut picker_rect = Rect::NOTHING;

        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 560.0))),
                focused: true,
                ..Default::default()
            },
            |ui| {
                ui.scope_builder(UiBuilder::new().max_rect(pane_rect), |ui| {
                    let res = render_virtual_table(ui, "test-900", &mut st, &disp, None, |ui, _dp, idx, _cols| {
                        ui.label(format!("Mod_{idx:04}"));
                    });
                    picker_rect = res.picker_rect;
                });
            },
        );
        out.drop_without_applying_deltas();

        assert!(picker_rect.left() >= pane_rect.left(), "picker left {} < pane left {}", picker_rect.left(), pane_rect.left());
        assert!(picker_rect.right() <= pane_rect.right() + 0.5, "picker right {} > pane right {}", picker_rect.right(), pane_rect.right());
    }

    #[test]
    fn headless_table_1836_rows_only_lays_out_visible_window() {
        let ctx = egui::Context::default();
        let mut st = ModTableState::default();
        let disp: Vec<usize> = (0..1836).collect();
        let screen = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 760.0));

        // First frame at top of list.
        let mut drawn_top = 0usize;
        let mut res_top = None;
        let out = ctx.run_ui(
            egui::RawInput { screen_rect: Some(screen), focused: true, ..Default::default() },
            |ui| {
                res_top = Some(render_virtual_table(ui, "test-1836", &mut st, &disp, None, |ui, _dp, idx, _cols| {
                    drawn_top += 1;
                    ui.label(format!("Mod_{idx:04}"));
                }));
            },
        );
        out.drop_without_applying_deltas();
        let res_top = res_top.unwrap();
        assert_eq!(drawn_top, res_top.rendered_range.len());
        assert!(res_top.rendered_range.len() < 80, "expected virtualized window < 80 rows, got {}", res_top.rendered_range.len());

        // Jump to off-screen row 1500.
        let mut drawn_jump = 0usize;
        let mut res_jump = None;
        let out = ctx.run_ui(
            egui::RawInput { screen_rect: Some(screen), focused: true, ..Default::default() },
            |ui| {
                res_jump = Some(render_virtual_table(ui, "test-1836", &mut st, &disp, Some(1500), |ui, _dp, idx, _cols| {
                    drawn_jump += 1;
                    ui.label(format!("Mod_{idx:04}"));
                }));
            },
        );
        out.drop_without_applying_deltas();
        let res_jump = res_jump.unwrap();
        assert_eq!(drawn_jump, res_jump.rendered_range.len());
        assert!(res_jump.rendered_range.len() < 80);
        // Second frame lets ScrollArea apply the updated offset if needed.
        let mut res_jump2 = None;
        let out = ctx.run_ui(
            egui::RawInput { screen_rect: Some(screen), focused: true, ..Default::default() },
            |ui| {
                res_jump2 = Some(render_virtual_table(ui, "test-1836", &mut st, &disp, None, |ui, _dp, idx, _cols| {
                    ui.label(format!("Mod_{idx:04}"));
                }));
            },
        );
        out.drop_without_applying_deltas();
        let range = res_jump2.unwrap().rendered_range;
        assert!(range.contains(&1500), "expected jump range {range:?} to contain row 1500");
    }

    #[test]
    fn set_width_clamps_non_positive_finite_values_and_defaults_compat_rank_to_untested() {
        let mut st = ModTableState::default();
        assert!(st.set_width(ModCol::Compat, -50.0));
        assert_eq!(st.width(ModCol::Compat), ModCol::Compat.spec().min_w);
        assert!(!st.set_width(ModCol::Compat, f32::NAN));
        assert_eq!(st.width(ModCol::Compat), ModCol::Compat.spec().min_w);

        let rows = vec![ModLine::divider("Group")];
        let cache = ModRowCache::rebuild(&rows, |_, _| unreachable!());
        assert_eq!(
            cache.rows[0].compat_rank,
            nvf_settings_layout::mod_runtime::CompatStatus::Untested.severity_rank()
        );
    }

    #[test]
    fn headless_table_keeps_pane_width_header_picker_fit_and_row_stride() {
        let ctx = egui::Context::default();
        let mut st = ModTableState::default();
        let disp: Vec<usize> = (0..10).collect();
        let pane_rect = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(536.0, 420.0));
        let mut outer_min_rect = Rect::NOTHING;
        let mut picker_rect = Rect::NOTHING;
        let mut body_rect = Rect::NOTHING;
        let mut row_tops = Vec::new();

        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 760.0))),
                focused: true,
                ..Default::default()
            },
            |ui| {
                let outer = ui.scope_builder(UiBuilder::new().max_rect(pane_rect), |ui| {
                    let res = render_virtual_table(ui, "test-pane-fit", &mut st, &disp, None, |ui, _dp, idx, _cols| {
                        row_tops.push(ui.max_rect().top());
                        ui.label(format!("Mod_{idx:04}"));
                    });
                    picker_rect = res.picker_rect;
                    body_rect = res.body_rect;
                });
                outer_min_rect = outer.response.rect;
            },
        );
        out.drop_without_applying_deltas();

        assert!(
            outer_min_rect.width() <= pane_rect.width() + 0.5,
            "outer width {} > pane width {}",
            outer_min_rect.width(),
            pane_rect.width()
        );
        assert!(
            body_rect.width() <= pane_rect.width() + 0.5,
            "body width {} > pane width {}",
            body_rect.width(),
            pane_rect.width()
        );
        assert!(
            picker_rect.top() >= pane_rect.top() - 0.5,
            "picker top {} < pane top {}",
            picker_rect.top(),
            pane_rect.top()
        );
        assert!(
            picker_rect.bottom() <= pane_rect.top() + HEADER_HEIGHT + 0.5,
            "picker bottom {} > header bottom {}",
            picker_rect.bottom(),
            pane_rect.top() + HEADER_HEIGHT
        );
        assert!(
            picker_rect.right() <= pane_rect.right() + 0.5,
            "picker right {} > pane right {}",
            picker_rect.right(),
            pane_rect.right()
        );
        assert!(row_tops.len() >= 2, "expected at least 2 rows drawn, got {}", row_tops.len());
        for pair in row_tops.windows(2) {
            let delta = pair[1] - pair[0];
            assert!(
                (delta - ROW_STRIDE).abs() <= 0.5,
                "row stride {delta} != {ROW_STRIDE} (tops {pair:?})"
            );
        }
    }

    #[test]
    fn cmp_version_is_strict_total_order_across_mixed_numeric_and_text_segments() {
        let samples = ["", "0", "1", "1.2", "1.10", "1a", "2", "10", "2.0", "2.0a", "2a", "beta"];
        for &a in &samples {
            assert_eq!(cmp_version(a, a), Ordering::Equal, "reflexivity failed for {a:?}");
            for &b in &samples {
                assert_eq!(
                    cmp_version(a, b),
                    cmp_version(b, a).reverse(),
                    "antisymmetry failed for {a:?} vs {b:?}"
                );
                for &c in &samples {
                    if cmp_version(a, b) == Ordering::Less && cmp_version(b, c) == Ordering::Less {
                        assert_eq!(
                            cmp_version(a, c),
                            Ordering::Less,
                            "transitivity failed for {a:?} < {b:?} < {c:?}"
                        );
                    }
                }
            }
        }
        assert_eq!(cmp_version("2", "10"), Ordering::Less);
        assert_eq!(cmp_version("10", "1a"), Ordering::Less);
        assert_eq!(cmp_version("2", "1a"), Ordering::Less);
        assert_eq!(cmp_version("1a", ""), Ordering::Less);
    }
}
