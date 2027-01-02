//! Plugins tab status filters, visible bulk toggle, and Send to top/bottom (`#7235` Wave 10a).

use super::super::*;

pub(in crate::app) fn mo2_read_only() -> bool {
    mods_warning::mo2_start(fnv_install::mo2::usvfs_loaded(), std::env::args_os().skip(1))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum PluginStatusFilter {
    #[default]
    All,
    Active,
    Inactive,
    Issues,
}

impl PluginStatusFilter {
    pub(in crate::app) const ALL: [Self; 4] = [Self::All, Self::Active, Self::Inactive, Self::Issues];

    pub(in crate::app) fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Active => "Active",
            Self::Inactive => "Inactive",
            Self::Issues => "Issues",
        }
    }

    pub(in crate::app) fn matches(self, active: bool, has_issue: bool) -> bool {
        match self {
            Self::All => true,
            Self::Active => active,
            Self::Inactive => !active,
            Self::Issues => has_issue,
        }
    }
}

/// Sets `active = on` for every entry index in `visible_indices` that is not `FalloutNV.esm`.
/// Returns the lowercased names of entries that actually changed.
pub(in crate::app) fn set_visible_plugins_active(
    entries: &mut [plugins::PluginEntry],
    visible_indices: &[usize],
    on: bool,
) -> Vec<String> {
    let mut changed = Vec::new();
    for &idx in visible_indices {
        let Some(entry) = entries.get_mut(idx) else { continue };
        if entry.name.eq_ignore_ascii_case("FalloutNV.esm") {
            continue;
        }
        if entry.active != on {
            entry.active = on;
            changed.push(entry.name.to_ascii_lowercase());
        }
    }
    changed
}

/// Moves plugin at `from` to the top (`fixed`, just below pinned base masters) or bottom (`len - 1`).
/// Refuses reordering if `FalloutNV.esm` is not pinned at the leading `..fixed` prefix.
/// Returns `true` if the list order changed.
pub(in crate::app) fn send_plugin_to_edge(
    entries: &mut Vec<plugins::PluginEntry>,
    from: usize,
    fixed: usize,
    to_top: bool,
) -> bool {
    if from >= entries.len() || from < fixed || entries[from].name.eq_ignore_ascii_case("FalloutNV.esm") {
        return false;
    }
    // Refuse if a base master sits after `fixed` (malformed imported order), so we never shift it.
    if entries[fixed..].iter().any(|e| e.name.eq_ignore_ascii_case("FalloutNV.esm")) {
        return false;
    }
    let target = if to_top { fixed } else { entries.len() - 1 };
    if target == from {
        return false;
    }
    let item = entries.remove(from);
    entries.insert(target, item);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, active: bool) -> plugins::PluginEntry {
        plugins::PluginEntry {
            name: name.to_string(),
            active,
        }
    }

    #[test]
    fn status_filter_matches_expected_states() {
        assert!(PluginStatusFilter::All.matches(false, false));
        assert!(PluginStatusFilter::Active.matches(true, false));
        assert!(!PluginStatusFilter::Active.matches(false, false));
        assert!(PluginStatusFilter::Inactive.matches(false, true));
        assert!(!PluginStatusFilter::Inactive.matches(true, false));
        assert!(PluginStatusFilter::Issues.matches(true, true));
        assert!(!PluginStatusFilter::Issues.matches(true, false));
    }

    #[test]
    fn set_visible_plugins_active_preserves_base_and_hidden_entries() {
        let mut list = vec![
            entry("FalloutNV.esm", true),
            entry("A.esp", false),
            entry("B.esp", false),
            entry("C.esp", true),
        ];
        // Only indices 0 and 1 are visible.
        let changed = set_visible_plugins_active(&mut list, &[0, 1], true);
        assert_eq!(changed, vec!["a.esp"]);
        assert!(list[0].active);
        assert!(list[1].active);
        assert!(!list[2].active);

        // Disabling visible leaves FalloutNV.esm active.
        let off = set_visible_plugins_active(&mut list, &[0, 1, 3], false);
        assert_eq!(off, vec!["a.esp", "c.esp"]);
        assert!(list[0].active);
        assert!(!list[1].active);
        assert!(!list[3].active);
    }

    #[test]
    fn send_plugin_to_edge_respects_fixed_base_masters() {
        let mut list = vec![
            entry("FalloutNV.esm", true),
            entry("A.esp", true),
            entry("B.esp", true),
            entry("C.esp", true),
        ];
        // Cannot move FalloutNV.esm
        assert!(!send_plugin_to_edge(&mut list, 0, 1, false));
        // Move C.esp to top -> sits at index 1 (below FalloutNV.esm)
        assert!(send_plugin_to_edge(&mut list, 3, 1, true));
        assert_eq!(list.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), vec!["FalloutNV.esm", "C.esp", "A.esp", "B.esp"]);
        // Move C.esp back to bottom -> sits at index 3
        assert!(send_plugin_to_edge(&mut list, 1, 1, false));
        assert_eq!(list.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), vec!["FalloutNV.esm", "A.esp", "B.esp", "C.esp"]);

        // Non-leading base master (imported malformed order) refuses reordering so FalloutNV.esm isn't shifted.
        let mut malformed = vec![
            entry("A.esp", true),
            entry("FalloutNV.esm", true),
            entry("B.esp", true),
        ];
        assert!(!send_plugin_to_edge(&mut malformed, 2, 0, true));
    }
}
