//! Non-extracting archive peek and bulk installed-download cleanup (`#7235` Wave 12b).

use super::super::*;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::time::SystemTime;

const MAX_PEEK_ENTRIES: usize = 20_000;
const MAX_PEEK_NAME_BYTES: usize = 8 * 1024 * 1024;
const MAX_PEEK_HEADER_BYTES: u64 = 16 * 1024 * 1024;

pub(in crate::app) type PeekCacheKey = (PathBuf, u64, Option<SystemTime>);

/// Snapshot identity of a download archive captured at confirmation time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct DownloadStamp {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    pub mtime: Option<SystemTime>,
}

pub(in crate::app) fn mo2_read_only() -> bool {
    mods_warning::mo2_start(fnv_install::mo2::usvfs_loaded(), std::env::args_os().skip(1))
}

fn check_not_link(path: &Path) -> std::io::Result<std::fs::Metadata> {
    let meta = std::fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(std::io::Error::new(
                ErrorKind::PermissionDenied,
                format!("Refusing linked path: {}", path.display()),
            ));
        }
    }
    #[cfg(not(windows))]
    {
        if meta.file_type().is_symlink() {
            return Err(std::io::Error::new(
                ErrorKind::PermissionDenied,
                format!("Refusing linked path: {}", path.display()),
            ));
        }
    }
    Ok(meta)
}

pub(in crate::app) fn peek_cache_key(dir: &Path, name: &str, size: u64) -> PeekCacheKey {
    let path = dir.join(name);
    let mtime = std::fs::symlink_metadata(&path).ok().and_then(|m| m.modified().ok());
    (path, size, mtime)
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

fn is_safe_archive_entry(raw: &str) -> bool {
    if raw.is_empty() || raw.contains('\0') || raw.starts_with('/') || raw.starts_with('\\') {
        return false;
    }
    let norm = raw.replace('\\', "/");
    let mut first = true;
    for seg in norm.split('/') {
        if seg.is_empty() {
            continue;
        }
        if first {
            first = false;
            // Reject Windows drive-letter prefixes like "C:"
            if seg.len() >= 2 && seg.as_bytes()[0].is_ascii_alphabetic() && seg.as_bytes()[1] == b':' {
                return false;
            }
        }
        if seg == ".." {
            return false;
        }
    }
    true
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
        if !is_safe_archive_entry(raw) {
            continue;
        }
        let norm = raw.replace('\\', "/");
        if norm.ends_with('/') {
            continue;
        }
        let parts: Vec<&str> = norm.split('/').filter(|s| !s.is_empty() && *s != ".").collect();
        if parts.is_empty() {
            continue;
        }
        file_count += 1;
        let leaf = parts[parts.len() - 1];
        let leaf_lower = leaf.to_ascii_lowercase();

        // Recognize fomod/ModuleConfig.xml or fomod/script.cs only at archive root or one wrapper
        // folder deep, matching installer root-selection rules (not docs/example/fomod/...).
        if (parts.len() == 2 && parts[0].eq_ignore_ascii_case("fomod"))
            || (parts.len() == 3 && parts[1].eq_ignore_ascii_case("fomod"))
        {
            if leaf_lower == "moduleconfig.xml" {
                has_fomod_xml = true;
            } else if leaf_lower == "script.cs" {
                has_fomod_script = true;
            }
        }
        if (parts.len() == 1 || parts.len() == 2) && leaf_lower == "wizard.txt" {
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

/// Checks ZIP End-Of-Central-Directory size before letting `ZipArchive::new` allocate.
fn check_zip_header_budget(file: &mut std::fs::File, file_len: u64) -> Result<(), String> {
    let tail_len = file_len.min(65_557) as usize;
    if tail_len < 22 {
        return Ok(());
    }
    file.seek(SeekFrom::End(-(tail_len as i64))).map_err(|e| e.to_string())?;
    let mut tail = vec![0u8; tail_len];
    file.read_exact(&mut tail).map_err(|e| e.to_string())?;
    file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    for i in (0..=tail.len() - 22).rev() {
        if tail[i..i + 4] == [0x50, 0x4b, 0x05, 0x06] {
            let cd_size = u32::from_le_bytes([tail[i + 12], tail[i + 13], tail[i + 14], tail[i + 15]]) as u64;
            if cd_size != u32::MAX as u64 && cd_size > MAX_PEEK_HEADER_BYTES {
                return Err("Archive central directory exceeds quick-peek limit.".into());
            }
            break;
        }
    }
    Ok(())
}

/// Checks the 32-byte 7z signature header's `next_header_size` before reading metadata.
fn check_7z_header_budget(file: &mut std::fs::File) -> Result<(), String> {
    let mut hdr = [0u8; 32];
    file.read_exact(&mut hdr).map_err(|e| e.to_string())?;
    file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    if &hdr[0..6] != b"7z\xbc\xaf\x27\x1c" {
        return Err("Not a valid 7z archive.".into());
    }
    let next_header_size = u64::from_le_bytes([
        hdr[20], hdr[21], hdr[22], hdr[23], hdr[24], hdr[25], hdr[26], hdr[27],
    ]);
    if next_header_size > MAX_PEEK_HEADER_BYTES {
        return Err("7z archive header exceeds quick-peek limit.".into());
    }
    Ok(())
}

/// Peeks inside a `.zip`, `.fomod`, or `.7z` archive in `downloads_dir` without extracting it.
pub(in crate::app) fn peek_download_archive(home: &EngineHome, downloads_dir: &Path, file_name: &str) -> Result<ArchivePeek, String> {
    if file_name.is_empty() || file_name.contains(['/', '\\', '\0']) || file_name == "." || file_name == ".." {
        return Err("Invalid archive filename.".into());
    }
    check_not_link(&home.root).map_err(|e| format!("{}: {e}", home.root.display()))?;
    check_not_link(downloads_dir).map_err(|e| format!("{}: {e}", downloads_dir.display()))?;
    let path = downloads_dir.join(file_name);
    let meta = check_not_link(&path).map_err(|e| format!("{}: {e}", path.display()))?;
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
        let mut file = std::fs::File::open(&path).map_err(|e| format!("{file_name}: {e}"))?;
        let file_len = file.metadata().map_err(|e| format!("{file_name}: {e}"))?.len();
        check_zip_header_budget(&mut file, file_len)?;
        let archive = zip::ZipArchive::new(file).map_err(|e| format!("{file_name}: {e}"))?;
        let total = archive.len();
        let cap = total.min(MAX_PEEK_ENTRIES);
        let mut names = Vec::with_capacity(cap.min(1024));
        let mut name_bytes = 0usize;
        let mut truncated = total > MAX_PEEK_ENTRIES;
        for name in archive.file_names().take(cap).flatten() {
            name_bytes = name_bytes.saturating_add(name.len());
            if name_bytes > MAX_PEEK_NAME_BYTES {
                truncated = true;
                break;
            }
            names.push(name.into_owned());
        }
        return Ok(classify_archive_entries(&names, truncated));
    }
    if lower.ends_with(".7z") {
        let mut file = std::fs::File::open(&path).map_err(|e| format!("{file_name}: {e}"))?;
        check_7z_header_budget(&mut file)?;
        let archive = sevenz_rust2::Archive::read(&mut file, &sevenz_rust2::Password::empty())
            .map_err(|e| format!("{file_name}: {e}"))?;
        let total = archive.files.len();
        let cap = total.min(MAX_PEEK_ENTRIES);
        let mut names = Vec::with_capacity(cap.min(1024));
        let mut name_bytes = 0usize;
        let mut truncated = total > MAX_PEEK_ENTRIES;
        for entry in archive.files.iter().take(cap) {
            if !entry.is_directory {
                name_bytes = name_bytes.saturating_add(entry.name.len());
                if name_bytes > MAX_PEEK_NAME_BYTES {
                    truncated = true;
                    break;
                }
                names.push(entry.name.clone());
            }
        }
        return Ok(classify_archive_entries(&names, truncated));
    }
    Ok(ArchivePeek {
        file_count: 0,
        truncated: false,
        plugins: Vec::new(),
        installer: ArchiveInstallerKind::Unknown,
        note: Some("Quick peek supports .zip, .fomod, and .7z archives.".into()),
    })
}

/// Resolves installed, non-copying downloads validated for bulk Trash, capturing fresh file
/// identity `(name, path, size, mtime)` for confirmation binding.
pub(in crate::app) fn collect_installed_downloads_for_trash(
    home: &EngineHome,
    downloads_dir: &Path,
    files: &[(String, u64)],
    installed_archives: &HashSet<String>,
    copying_lower: &HashSet<String>,
    game: Option<&GameInstall>,
    mo2_ro: bool,
) -> Result<Vec<DownloadStamp>, String> {
    if mo2_ro {
        return Err("Cannot remove downloads in read-only MO2 mode.".into());
    }
    check_not_link(&home.root).map_err(|e| format!("{}: {e}", home.root.display()))?;
    let dir_meta = match check_not_link(downloads_dir) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{}: {e}", downloads_dir.display())),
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
        let lower = name.to_ascii_lowercase();
        if copying_lower.contains(&lower) || !installed_archives.contains(&lower) {
            continue;
        }
        if name.is_empty() || name.contains(['/', '\\', '\0']) || name == "." || name == ".." {
            continue;
        }
        let path = downloads_dir.join(name);
        let meta = match check_not_link(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        if !meta.is_file() {
            return Err(format!("Refusing unsafe download entry: {name}."));
        }
        let canon_file = std::fs::canonicalize(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if !canon_file.starts_with(&canon_dir) {
            return Err(format!("Download escapes downloads folder: {name}."));
        }
        guard_write(&path, game).map_err(|e| e.to_string())?;
        targets.push(DownloadStamp {
            name: name.clone(),
            path,
            size: meta.len(),
            mtime: meta.modified().ok(),
        });
    }
    Ok(targets)
}

/// Moves all installed downloads matching `expected_snapshot` (exact names, sizes, and mtimes)
/// to the OS Trash. Refuses if any file was added, removed, or modified since confirmation.
#[allow(clippy::too_many_arguments)]
pub(in crate::app) fn trash_installed_downloads(
    home: &EngineHome,
    downloads_dir: &Path,
    files: &[(String, u64)],
    installed_archives: &HashSet<String>,
    copying_lower: &HashSet<String>,
    expected_snapshot: &[DownloadStamp],
    game: Option<&GameInstall>,
    mo2_ro: bool,
) -> Result<usize, String> {
    let live = collect_installed_downloads_for_trash(home, downloads_dir, files, installed_archives, copying_lower, game, mo2_ro)?;
    if live != expected_snapshot {
        return Err("Installed downloads changed since confirmation; click again to reconfirm.".into());
    }
    let count = live.len();
    if count > 0 {
        let paths: Vec<PathBuf> = live.into_iter().map(|s| s.path).collect();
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

        let script = classify_archive_entries(&["wrapper/fomod/script.cs".into(), "base.esm".into()], false);
        assert_eq!(script.installer, ArchiveInstallerKind::FomodScript);

        // Deeply nested docs/example/fomod/ModuleConfig.xml must NOT trigger FOMOD XML.
        let nested = classify_archive_entries(
            &["docs/example/fomod/ModuleConfig.xml".into(), "../escape.esp".into(), "Mod.esp".into()],
            false,
        );
        assert_eq!(nested.installer, ArchiveInstallerKind::Loose);
        assert_eq!(nested.plugins, vec!["Mod.esp"]);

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
    fn collect_installed_downloads_skips_uninstalled_and_copying_and_detects_replacement() {
        let root = std::env::temp_dir().join(format!("nvf-w12b-trash-{}", uuid::Uuid::new_v4()));
        let dl = root.join("downloads");
        std::fs::create_dir_all(&dl).unwrap();
        std::fs::write(dl.join("a.zip"), b"1").unwrap();
        std::fs::write(dl.join("B.zip"), b"2").unwrap();
        std::fs::write(dl.join("c.zip"), b"3").unwrap();
        let home = EngineHome::new(root.clone());
        let files = vec![("a.zip".into(), 1), ("B.zip".into(), 1), ("c.zip".into(), 1)];
        let installed: HashSet<String> = ["a.zip".into(), "b.zip".into()].into_iter().collect();
        // Case-insensitive match skips B.zip when b.zip is copying
        let copying: HashSet<String> = ["b.zip".into()].into_iter().collect();

        assert!(collect_installed_downloads_for_trash(&home, &dl, &files, &installed, &copying, None, true).is_err());
        let snap = collect_installed_downloads_for_trash(&home, &dl, &files, &installed, &copying, None, false).unwrap();
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].name, "a.zip");

        // Replacing a.zip with different content invalidates the snapshot even under the same filename.
        std::fs::write(dl.join("a.zip"), b"12345").unwrap();
        assert!(trash_installed_downloads(&home, &dl, &files, &installed, &copying, &snap, None, false).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
