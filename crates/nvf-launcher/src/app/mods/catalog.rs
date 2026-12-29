//! Optional offline compatibility catalog loaded from a local `compat-index.json`
//! (`nvforever.modcompat.catalog/1`, e.g. from `NVForever-ModCompat`; `#5598`, `#6923`).
//!
//! Kept isolated as its own module/commit so it can be adopted or dropped independently
//! of the core classifier and script-check workflow while `#5598` Q A–D is decided.
//! Never fetched over the network implicitly; when absent, every row relies purely on
//! local inspection. Co-authored with `@jojokengly` (`#10194`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use nvf_settings_layout::mod_runtime::CatalogHint;
use serde::Deserialize;

/// Optional offline compatibility catalog keyed by Nexus mod ID, plugin filename, or
/// normalized catalog ID.
#[derive(Debug, Default, Clone)]
pub(in crate::app) struct CompatCatalog {
    by_nexus_id: HashMap<u64, CatalogHint>,
    by_plugin: HashMap<String, CatalogHint>,
    by_id: HashMap<String, CatalogHint>,
}

#[derive(Deserialize)]
struct CatalogFile {
    #[serde(default)]
    mods: Vec<CatalogMod>,
}

#[derive(Deserialize)]
struct CatalogMod {
    id: String,
    #[serde(default)]
    nexus_id: Option<u64>,
    #[serde(default)]
    required_plugins: Vec<String>,
    #[serde(default)]
    status: String,
    #[serde(default)]
    check_depth: String,
    #[serde(default)]
    tested_nvf_commit: Option<String>,
    #[serde(default)]
    notes: String,
}

impl CompatCatalog {
    /// Loads `compat-index.json` from `NVF_MODCOMPAT_INDEX`, `<home>/compat-index.json`, or
    /// beside the launcher binary when present. Returns an empty catalog if none is found or
    /// if a candidate file cannot be parsed.
    pub(in crate::app) fn load_optional(home_root: Option<&Path>) -> Self {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Ok(env_path) = std::env::var("NVF_MODCOMPAT_INDEX") {
            let trimmed = env_path.trim();
            if !trimmed.is_empty() {
                candidates.push(PathBuf::from(trimmed));
            }
        }
        if let Some(root) = home_root {
            candidates.push(root.join("compat-index.json"));
        }
        if let Some(dir) = std::env::current_exe().ok().as_deref().and_then(Path::parent) {
            candidates.push(dir.join("compat-index.json"));
        }
        for path in candidates {
            if let Ok(bytes) = std::fs::read(&path) {
                if let Ok(cat) = Self::parse_json(&bytes) {
                    return cat;
                }
            }
        }
        Self::default()
    }

    /// Parses `nvforever.modcompat.catalog/1` JSON bytes into an in-memory lookup table.
    pub(crate) fn parse_json(bytes: &[u8]) -> Result<Self, String> {
        let file: CatalogFile =
            serde_json::from_slice(bytes).map_err(|e| format!("invalid compat-index.json: {e}"))?;
        let mut out = Self::default();
        for m in file.mods {
            let hint = CatalogHint {
                status: m.status,
                check_depth: m.check_depth,
                tested_commit: m.tested_nvf_commit,
                notes: m.notes,
            };
            if let Some(nid) = m.nexus_id {
                out.by_nexus_id.insert(nid, hint.clone());
            }
            for plug in m.required_plugins {
                out.by_plugin.insert(plug.to_ascii_lowercase(), hint.clone());
            }
            out.by_id.insert(m.id.to_ascii_lowercase(), hint);
        }
        Ok(out)
    }

    /// Looks up a compatibility hint with explicit precedence:
    /// 1. `meta_mod_id` (ready for M2 `meta.ini` `modid=`)
    /// 2. Nexus ID parsed from `folder_name`
    /// 3. Any plugin in `mod_plugins` (case-insensitive)
    /// 4. Normalized `folder_name` matching catalog `id`
    pub(crate) fn lookup(
        &self,
        meta_mod_id: Option<u64>,
        folder_name: &str,
        mod_plugins: &[String],
    ) -> Option<&CatalogHint> {
        if self.by_id.is_empty() && self.by_nexus_id.is_empty() && self.by_plugin.is_empty() {
            return None;
        }
        if let Some(hit) = meta_mod_id.and_then(|nid| self.by_nexus_id.get(&nid)) {
            return Some(hit);
        }
        if let Some(hit) = extract_nexus_id(folder_name).and_then(|nid| self.by_nexus_id.get(&nid)) {
            return Some(hit);
        }
        for plug in mod_plugins {
            if let Some(hit) = self.by_plugin.get(&plug.to_ascii_lowercase()) {
                return Some(hit);
            }
        }
        let norm: String = folder_name
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        self.by_id.get(norm.trim_matches('_'))
    }
}

/// Extracts a Nexus mod ID from common Vortex/Nexus archive folder naming
/// (`Mod Name-66666-4-4-1712345678` or `Mod Name 66666 4.4 ...`).
pub(crate) fn extract_nexus_id(folder_name: &str) -> Option<u64> {
    let bytes = folder_name.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'-' || bytes[i] == b' ' {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            let digits = end - start;
            if (4..=6).contains(&digits) && (end == bytes.len() || bytes[end] == b'-' || bytes[end] == b' ') {
                if let Ok(val) = folder_name[start..end].parse::<u64>() {
                    // Skip calendar years (1990..=2099) that could appear as 4-digit tokens.
                    if !(1990..=2099).contains(&val) {
                        return Some(val);
                    }
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meta_mod_id_takes_precedence_over_folder_nexus_id() {
        let sample = br#"{
            "schema": "nvforever.modcompat.catalog/1",
            "mods": [
                {
                    "id": "meta_entry",
                    "nexus_id": 77777,
                    "required_plugins": ["Other.esp"],
                    "status": "verified_live",
                    "check_depth": "save_reload",
                    "notes": "From meta.ini"
                },
                {
                    "id": "folder_entry",
                    "nexus_id": 66666,
                    "status": "partial_issues",
                    "notes": "From folder name"
                }
            ]
        }"#;
        let cat = CompatCatalog::parse_json(sample).unwrap();
        let hit = cat.lookup(Some(77777), "Some Mod-66666-1-0", &[]).expect("meta match");
        assert_eq!(hit.status, "verified_live");
        assert_eq!(hit.notes, "From meta.ini");
        // Falls back to folder-name Nexus ID when meta_mod_id is absent or unmatched.
        let folder_hit = cat.lookup(None, "Some Mod-66666-1-0", &[]).expect("folder nexus match");
        assert_eq!(folder_hit.status, "partial_issues");
    }

    #[test]
    fn extracts_nexus_id_and_falls_back_to_plugin_and_id() {
        assert_eq!(extract_nexus_id("Just Assorted Mods-66666-4-4-1712345678"), Some(66666));
        assert_eq!(extract_nexus_id("JohnnyGuitar NVSE 66927 5.28 2026-05-30T08-10Z"), Some(66927));
        assert_eq!(extract_nexus_id("Release 2025 Final"), None);
        assert_eq!(extract_nexus_id("PlainFolderName"), None);

        let sample = br#"{
            "schema": "nvforever.modcompat.catalog/1",
            "mods": [
                {
                    "id": "synth_verified",
                    "nexus_id": 66666,
                    "required_plugins": ["SynthVerified.esp"],
                    "status": "verified_live",
                    "check_depth": "save_reload",
                    "tested_nvf_commit": "abc123456789",
                    "notes": "Verified clean"
                }
            ]
        }"#;
        let cat = CompatCatalog::parse_json(sample).unwrap();
        let by_plug = cat.lookup(None, "RenamedFolder", &["synthverified.esp".into()]).expect("plugin match");
        assert_eq!(by_plug.check_depth, "save_reload");
        let by_id = cat.lookup(None, "Synth Verified!", &[]);
        // Note: trailing '!' trims to '_' -> trimmed -> matches "synth_verified".
        assert_eq!(by_id.expect("normalized id match").tested_commit.as_deref(), Some("abc123456789"));
    }

    #[test]
    fn malformed_json_returns_err_and_empty_catalog_returns_none() {
        assert!(CompatCatalog::parse_json(b"{not valid json").is_err());
        let empty = CompatCatalog::default();
        assert!(empty.lookup(Some(66666), "Mod-66666-1-0", &["a.esp".into()]).is_none());
    }
}
