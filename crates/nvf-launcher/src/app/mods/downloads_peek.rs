//! Non-extracting archive peek and bulk installed-download cleanup (`#7235` Wave 12b).

use super::super::*;
use std::io::ErrorKind;

const MAX_PEEK_ENTRIES: usize = 20_000;

pub(in crate::app) fn mo2_read_only() -> bool {
    mods_warning::mo2_start(fnv_install::mo2::usvfs_loaded(), std::env::args_os().skip(1))
}

fn check_not_link(path: &Path) -> Result<std::fs::Metadata, String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(format!("Refusing linked path: {}", path.display()));
        }
    }
    #[cfg(not(windows))]
    {
        if meta.file_type().is_symlink() {
            return Err(format!("Refusing linked path: {}", path.display()));
        }
    }
    Ok(meta)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum ArchiveInstallerKind {
    FomodXml,
    FomodScript,
    Bain,
    Loose,
    Unknown,
}

impl ArchiveInstallerKind {
    pub(in crate::app) fn label(self) -> &'static str {
        match self {
            Self::FomodXml => "FOMOD XML",
            Self::FomodScript => "FOMOD C#",
            Self::Bain => "BAIN",
            Self::Loose => "Loose",
            Self::Unknown => "Archive",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct ArchivePeek {
    pub file_count: usize,
    pub truncated: bool,
    pub plugins: Vec<String>,
    pub installer: ArchiveInstallerKind,
    pub note: Option<String>,
}

impl ArchivePeek {
    pub(in crate::app) fn summary(&self) -> String {
        if let Some(n) = &self.note {
            return n.clone();
        }
        let plus = if self.truncated { "+" } else { "" };
        let plugs = if self.plugins.is_empty() {
            "no plugins".to_string()
        } else if self.plugins.len() <= 3 {
            self.plugins.join(", ")
        } else {
            format!("{}, +{} more", self.plugins[..3].join(", "), self.plugins.len() - 3)
        };
        format!("{} · {}{} files · {}", self.installer.label(), self.file_count, plus, plugs)
    }
}

fn is_bain_numbered_dir(seg: &str) -> bool {
    let b = seg.as_bytes();
    let mut digits = 0;
    while digits < b.len() && b[digits].is_ascii_digit() {
        digits += 1;
    }
    digits >= 2 && digits < b.len() && matches!(b[digits], b' ' | b'-' | b'_' | b'.')
}

/// Classifies archive entry paths without extracting any bytes.
pub(in crate::app) fn classify_archive_entries(entries: &[String], truncated: bool) -> ArchivePeek {
    let mut has_fomod_xml = false;
    let mut has_fomod_script = false;
    let mut has_wizard_txt = false;
    let mut bain_dirs: HashSet<String> = HashSet::new();
    let mut plugins: Vec<String> = Vec::new();
    let mut seen_plugins: HashSet<String> = HashSet::new();
    let mut file_count = 0usize;

    for raw in entries {
        let norm = raw.replace('\\', "/");
        let trimmed = norm.trim_start_matches('/');
        if trimmed.is_empty() || trimmed.ends_with('/') {
            continue;
        }
        file_count += 1;
        let parts: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
        if parts.is_empty() {
            continue;
        }
        let leaf = parts[parts.len() - 1];
        let leaf_lower = leaf.to_ascii_lowercase();

        // Check fomod/ModuleConfig.xml or fomod/script.cs at depth 1 or 2.
        if parts.len() >= 2 && parts[parts.len() - 2].eq_ignore_ascii_case("fomod") {
            if leaf_lower == "moduleconfig.xml" {
                has_fomod_xml = true;
            } else if leaf_lower == "script.cs" {
                has_fomod_script = true;
            }
        }
        if leaf_lower == "wizard.txt" {
            has_wizard_txt = true;
        }
        if parts.len() >= 2 && is_bain_numbered_dir(parts[0]) {
            bain_dirs.insert(parts[0].to_ascii_lowercase());
        } else if parts.len() >= 3 && is_bain_numbered_dir(parts[1]) {
            bain_dirs.insert(parts[1].to_ascii_lowercase());
        }

        if (leaf_lower.ends_with(".esp") || leaf_lower.ends_with(".esm")) && seen_plugins.insert(leaf_lower) {
            plugins.push(leaf.to_string());
        }
    }
    plugins.sort_by_key(|p| p.to_ascii_lowercase());

    let installer = if has_fomod_xml {
        ArchiveInstallerKind::FomodXml
    } else if has_fomod_script {
        ArchiveInstallerKind::FomodScript
    } else if has_wizard_txt || bain_dirs.len() >= 2 {
        ArchiveInstallerKind::Bain
    } else {
        ArchiveInstallerKind::Loose
    };

    ArchivePeek {
        file_count,
        truncated,
        plugins,
        installer,
        note: None,
    }
}

/// Peeks inside a `.zip`, `.fomod`, or `.7z` archive in `downloads_dir` without extracting it.
pub(in crate::app) fn peek_download_archive(home: &EngineHome, downloads_dir: &Path, file_name: &str) -> Result<ArchivePeek, String> {
    if file_name.is_empty() || file_name.contains(['/', '\\', '\0']) || file_name == "." || file_name == ".." {
        return Err("Invalid archive filename.".into());
    }
    check_not_link(&home.root)?;
    check_not_link(downloads_dir)?;
    let path = downloads_dir.join(file_name);
    let meta = check_not_link(&path)?;
    if !meta.is_file() {
        return Err(format!("Archive is not a regular file: {file_name}."));
    }
    let canon_dir = std::fs::canonicalize(downloads_dir).map_err(|e| format!("{}: {e}", downloads_dir.display()))?;
    let canon_file = std::fs::canonicalize(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !canon_file.starts_with(&canon_dir) {
        return Err("Refusing to peek archive outside downloads folder.".into());
    }

    let lower = file_name.to_ascii_lowercase();
    if lower.ends_with(".zip") || lower.ends_with(".fomod") {
        let file = std::fs::File::open(&path).map_err(|e| format!("{file_name}: {e}"))?;
        let archive = zip::ZipArchive::new(file).map_err(|e| format!("{file_name}: {e}"))?;
        let total = archive.len();
        let cap = total.min(MAX_PEEK_ENTRIES);
        let mut names = Vec::with_capacity(cap);
        for name in archive.file_names().take(cap).flatten() {
            names.push(name.into_owned());
        }
        return Ok(classify_archive_entries(&names, total > MAX_PEEK_ENTRIES));
    }
    if lower.ends_with(".7z") {
        let mut file = std::fs::File::open(&path).map_err(|e| format!("{file_name}: {e}"))?;
        let archive = sevenz_rust2::Archive::read(&mut file, &sevenz_rust2::Password::empty())
            .map_err(|e| format!("{file_name}: {e}"))?;
        let total = archive.files.len();
        let cap = total.min(MAX_PEEK_ENTRIES);
        let mut names = Vec::with_capacity(cap);
        for entry in archive.files.iter().take(cap) {
            if !entry.is_directory {
                names.push(entry.name.clone());
            }
        }
        return Ok(classify_archive_entries(&names, total > MAX_PEEK_ENTRIES));
    }
    Ok(ArchivePeek {
        file_count: 0,
        truncated: false,
        plugins: Vec::new(),
        installer: ArchiveInstallerKind::Unknown,
        note: Some("Quick peek supports .zip, .fomod, and .7z archives.".into()),
    })
}

/// Resolves installed, non-copying downloads validated for bulk Trash.
pub(in crate::app) fn collect_installed_downloads_for_trash(
    home: &EngineHome,
    downloads_dir: &Path,
    files: &[(String, u64)],
    installed_archives: &HashSet<String>,
    copying: &[String],
    game: Option<&GameInstall>,
    mo2_ro: bool,
) -> Result<Vec<(String, PathBuf)>, String> {
    if mo2_ro {
        return Err("Cannot remove downloads in read-only MO2 mode.".into());
    }
    check_not_link(&home.root)?;
    let dir_meta = match check_not_link(downloads_dir) {
        Ok(m) => m,
        Err(e) if e.contains("No such file") => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    if !dir_meta.is_dir() {
        return Err("Downloads path is not a directory.".into());
    }
    let canon_home = std::fs::canonicalize(&home.root).map_err(|e| format!("{}: {e}", home.root.display()))?;
    let canon_dir = std::fs::canonicalize(downloads_dir).map_err(|e| format!("{}: {e}", downloads_dir.display()))?;
    if !canon_dir.starts_with(&canon_home) {
        return Err("Refusing to remove downloads outside launcher home.".into());
    }

    let mut targets = Vec::new();
    for (name, _) in files {
        if copying.iter().any(|c| c == name) {
            continue;
        }
        if !installed_archives.contains(&name.to_ascii_lowercase()) {
            continue;
        }
        if name.is_empty() || name.contains(['/', '\\', '\0']) || name == "." || name == ".." {
            continue;
        }
        let path = downloads_dir.join(name);
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(format!("Refusing unsafe download entry: {name}."));
        }
        let canon_file = std::fs::canonicalize(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if !canon_file.starts_with(&canon_dir) {
            return Err(format!("Download escapes downloads folder: {name}."));
        }
        guard_write(&path, game).map_err(|e| e.to_string())?;
        targets.push((name.clone(), path));
    }
    Ok(targets)
}

/// Moves all installed downloads matching `expected_snapshot` to the OS Trash.
#[allow(clippy::too_many_arguments)]
pub(in crate::app) fn trash_installed_downloads(
    home: &EngineHome,
    downloads_dir: &Path,
    files: &[(String, u64)],
    installed_archives: &HashSet<String>,
    copying: &[String],
    expected_snapshot: &[String],
    game: Option<&GameInstall>,
    mo2_ro: bool,
) -> Result<usize, String> {
    let targets = collect_installed_downloads_for_trash(home, downloads_dir, files, installed_archives, copying, game, mo2_ro)?;
    let live: Vec<String> = targets.iter().map(|(n, _)| n.clone()).collect();
    if live != expected_snapshot {
        return Err("Installed downloads changed since confirmation; click again to reconfirm.".into());
    }
    let count = targets.len();
    if count > 0 {
        let paths: Vec<PathBuf> = targets.into_iter().map(|(_, p)| p).collect();
        trash::delete_all(&paths).map_err(|e| format!("Could not move downloads to Trash: {e}"))?;
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn classify_archive_entries_identifies_fomod_bain_loose_and_plugins() {
        let fomod = classify_archive_entries(
            &["fomod/ModuleConfig.xml".into(), "Data/Mod.esp".into(), "textures/a.dds".into()],
            false,
        );
        assert_eq!(fomod.installer, ArchiveInstallerKind::FomodXml);
        assert_eq!(fomod.file_count, 3);
        assert_eq!(fomod.plugins, vec!["Mod.esp"]);

        let script = classify_archive_entries(&["fomod/script.cs".into(), "base.esm".into()], false);
        assert_eq!(script.installer, ArchiveInstallerKind::FomodScript);

        let bain = classify_archive_entries(
            &["00 Core/core.esp".into(), "01 Patch/patch.esp".into()],
            false,
        );
        assert_eq!(bain.installer, ArchiveInstallerKind::Bain);
        assert_eq!(bain.plugins, vec!["core.esp", "patch.esp"]);
    }

    #[test]
    fn peek_download_archive_reads_zip_without_extracting_and_refuses_symlinks() {
        let root = std::env::temp_dir().join(format!("nvf-w12b-peek-{}", uuid::Uuid::new_v4()));
        let dl = root.join("downloads");
        std::fs::create_dir_all(&dl).unwrap();
        let zip_path = dl.join("sample.zip");
        {
            let f = std::fs::File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("fomod/ModuleConfig.xml", opts).unwrap();
            zw.write_all(b"<config/>").unwrap();
            zw.start_file("Sample.esp", opts).unwrap();
            zw.write_all(b"TES4").unwrap();
            zw.finish().unwrap();
        }
        let home = EngineHome::new(root.clone());
        let peek = peek_download_archive(&home, &dl, "sample.zip").unwrap();
        assert_eq!(peek.installer, ArchiveInstallerKind::FomodXml);
        assert_eq!(peek.file_count, 2);
        assert_eq!(peek.plugins, vec!["Sample.esp"]);

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&zip_path, dl.join("link.zip")).unwrap();
            assert!(peek_download_archive(&home, &dl, "link.zip").is_err());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn collect_installed_downloads_skips_uninstalled_and_copying_and_enforces_mo2() {
        let root = std::env::temp_dir().join(format!("nvf-w12b-trash-{}", uuid::Uuid::new_v4()));
        let dl = root.join("downloads");
        std::fs::create_dir_all(&dl).unwrap();
        std::fs::write(dl.join("a.zip"), b"1").unwrap();
        std::fs::write(dl.join("b.zip"), b"2").unwrap();
        std::fs::write(dl.join("c.zip"), b"3").unwrap();
        let home = EngineHome::new(root.clone());
        let files = vec![("a.zip".into(), 1), ("b.zip".into(), 1), ("c.zip".into(), 1)];
        let installed: HashSet<String> = ["a.zip".into(), "b.zip".into()].into_iter().collect();
        let copying = vec!["b.zip".to_string()];

        assert!(collect_installed_downloads_for_trash(&home, &dl, &files, &installed, &copying, None, true).is_err());
        let found = collect_installed_downloads_for_trash(&home, &dl, &files, &installed, &copying, None, false).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, "a.zip");
        // Snapshot mismatch refuses trash
        assert!(trash_installed_downloads(&home, &dl, &files, &installed, &copying, &["other.zip".into()], None, false).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
