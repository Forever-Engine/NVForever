//! MO2's top-level metadata. Only the requested General keys belong to this editor.
use super::*;
use std::fs;
use std::io::{ErrorKind, Read, Write};

const LIMIT: usize = 256 * 1024;

pub(super) fn read_only() -> bool {
    mods_warning::mo2_start(fnv_install::mo2::usvfs_loaded(), std::env::args_os().skip(1))
}

fn checked(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
        Ok(meta) => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    return Err(format!("Reparse point: {}", path.display()));
                }
            }
            if meta.is_symlink() || !(meta.is_file() || meta.is_dir()) {
                return Err(format!("Unsafe metadata path: {}", path.display()));
            }
            Ok(())
        }
    }
}

fn target(home: &EngineHome, name: &str) -> Result<PathBuf, String> {
    if App::one_name(name)? != name {
        return Err("Invalid mod name".into());
    }
    let mods = home.mods();
    let folder = mods.join(name);
    let path = folder.join("meta.ini");
    for part in [&home.root, &mods, &folder, &path] {
        checked(part)?;
    }
    let root = mods.canonicalize().map_err(|e| e.to_string())?;
    let dir = folder.canonicalize().map_err(|e| e.to_string())?;
    if !folder.is_dir() || dir.parent() != Some(root.as_path()) {
        return Err("Expected a folder inside mods".into());
    }
    Ok(path)
}

fn read(path: &Path) -> Result<String, String> {
    let file = match fs::File::open(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(String::new()),
        other => other.map_err(|e| e.to_string())?,
    };
    let mut text = String::new();
    file.take(LIMIT as u64 + 1).read_to_string(&mut text).map_err(|e| e.to_string())?;
    if text.len() > LIMIT {
        return Err("meta.ini exceeds 256 KiB".into());
    }
    Ok(text)
}

fn section(line: &str) -> Option<&str> {
    line.trim().strip_prefix('[')?.strip_suffix(']').map(str::trim)
}

fn key(line: &str) -> Option<&str> {
    let (key, _) = line.split_once('=')?;
    Some(key.trim())
}

pub(in crate::app) fn value(text: &str, field: &str) -> Option<String> {
    let mut general = false;
    for line in text.trim_start_matches('\u{feff}').lines() {
        if let Some(header) = section(line) {
            general = header.eq_ignore_ascii_case("General");
        } else if general && key(line).is_some_and(|k| k.eq_ignore_ascii_case(field)) {
            // An explicit empty notes key overrides a legacy note.
            let raw = line.split_once('=')?.1.trim();
            let raw = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(raw);
            // The shared Qt reader trims unquoted input. Protect spaces inside quotes.
            let escaped = if raw.trim() == raw { raw.to_owned() } else { format!("!{raw}!") };
            let ini = format!("[General]\n{field}={escaped}");
            let mut decoded = fnv_install::mo2::ini_value(&ini, "General", field).unwrap_or_default();
            if raw.trim() != raw {
                decoded.pop();
                decoded.remove(0);
            }
            return Some(if decoded.starts_with("@@") { decoded[1..].to_owned() } else { decoded });
        }
    }
    None
}

pub(in crate::app) fn note(home: &EngineHome, name: &str, text: &str) -> String {
    if App::one_name(name).is_err() {
        return String::new();
    }
    value(text, "notes").unwrap_or_else(|| fs::read_to_string(home.root.join("mod-meta").join(name).join("note.txt")).unwrap_or_default())
}

pub(in crate::app) fn load(home: &EngineHome, name: &str) -> Result<String, String> {
    read(&target(home, name)?)
}

fn encode(value: &str) -> String {
    let mut out = String::new();
    let quote = value.trim() != value || value.contains([',', ';', '=']);
    if quote {
        out.push('"');
    }
    if value.starts_with('@') {
        out.push('@');
    }
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '"' => out.push_str("\\\""),
            _ => out.push(c),
        }
    }
    if quote {
        out.push('"');
    }
    out
}

fn update(text: &str, updates: &[(&str, &str)]) -> String {
    let body = text.trim_start_matches('\u{feff}');
    let newline = if body.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = String::from(&text[..text.len() - body.len()]);
    let mut general = false;
    let mut insert = None;
    let mut missing = updates.to_vec();
    for line in body.split_inclusive('\n') {
        if let Some(header) = section(line) {
            general = header.eq_ignore_ascii_case("General");
        }
        if general {
            if let Some(k) = key(line) {
                if let Some((_, v)) = updates.iter().find(|(field, _)| k.eq_ignore_ascii_case(field)) {
                    missing.retain(|(field, _)| !k.eq_ignore_ascii_case(field));
                    out.push_str(&line[..=line.find('=').unwrap()]);
                    out.push_str(&encode(v));
                    out.push_str(&line[line.trim_end_matches(['\r', '\n']).len()..]);
                    insert = Some(out.len());
                    continue;
                }
            }
        }
        out.push_str(line);
        if general {
            insert = Some(out.len());
        }
    }
    if !missing.is_empty() {
        let pos = insert.unwrap_or(out.len());
        let mut block = String::new();
        if pos > text.len() - body.len() && !out[..pos].ends_with('\n') {
            block.push_str(newline);
        }
        if insert.is_none() {
            block.push_str("[General]");
            block.push_str(newline);
        }
        for (k, v) in missing {
            block.push_str(&format!("{k}={}{newline}", encode(v)));
        }
        if pos == out.len() && !body.is_empty() && !body.ends_with('\n') {
            block.truncate(block.len() - newline.len());
        }
        out.insert_str(pos, &block);
    }
    out
}

pub(super) fn write_general_keys(
    home: &EngineHome,
    game: Option<&GameInstall>,
    mod_name: &str,
    updates: &[(&str, &str)],
    mo2_read_only: bool,
) -> Result<(), String> {
    if mo2_read_only {
        return Err("Mod metadata is read-only under MO2.".into());
    }
    let path = target(home, mod_name)?;
    let temp = path.with_file_name(format!(".meta-{}.tmp", uuid::Uuid::new_v4()));
    for file in [&path, &temp] {
        guard_write(file, game).map_err(|e| e.to_string())?;
    }
    let text = update(&read(&path)?, updates);
    if text.len() > LIMIT {
        return Err("Updated meta.ini exceeds 256 KiB".into());
    }
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temp).map_err(|e| e.to_string())?;
    let result = file.write_all(text.as_bytes()).and_then(|()| file.sync_all());
    drop(file);
    result.and_then(|()| fs::rename(&temp, &path)).map_err(|e| {
        let _ = fs::remove_file(temp);
        e.to_string()
    })
}

// Read before replacement, while both the previous mod and unpacked installer exist.
pub(in crate::app) fn install_version(mods: &Path, name: &str, root: &Path) -> Option<String> {
    crate::fomod::package_version(root).or_else(|| {
        let home = EngineHome::new(mods.parent()?);
        value(&load(&home, name).ok()?, "version")
    })
}

pub(super) fn record_install(home: &EngineHome, game: Option<&GameInstall>, name: &str, source: &Path, version: Option<&str>) -> Result<(), String> {
    let file = source.file_name().and_then(|f| f.to_str()).ok_or("Invalid source filename")?;
    let mut updates = vec![("installationFile", file)];
    if let Some(v) = version {
        updates.push(("version", v));
    }
    write_general_keys(home, game, name, &updates, read_only())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (EngineHome, PathBuf) {
        let home = EngineHome::new(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        let folder = home.mods().join("Example");
        fs::create_dir_all(&folder).unwrap();
        (home, folder.join("meta.ini"))
    }

    #[test]
    fn note_precedence_and_byte_array() {
        let (home, path) = fixture();
        let dir = home.root.join("mod-meta/Example");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("note.txt"), "legacy").unwrap();
        let get = || note(&home, "Example", &load(&home, "Example").unwrap());
        assert_eq!(get(), "legacy");
        fs::write(&path, "[General]\nversion=2\n[Other]\nnotes=wrong").unwrap();
        assert_eq!(get(), "legacy");
        fs::write(&path, "\u{feff}[General]\nnotes=@ByteArray(caf\\xc3\\xa9\\nline\\r)").unwrap();
        assert_eq!(get(), "café\nline\r");
        fs::write(&path, "[General]\nnotes=").unwrap();
        assert_eq!(get(), "");
        fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn preserves_sections_endings_and_final_newline() {
        for end in ["", "\n", "\r\n"] {
            let text = format!("\u{feff}[General]\r\n; a\nNotes =old\r\nother=ok\n[Files]\r\nnotes=x{end}");
            let edited = update(&text, &[("notes", "one\ntwo\r\\three"), ("category", "4,")]);
            assert_eq!(
                edited,
                text.replace("old", "one\\ntwo\\r\\\\three").replace("[Files]", "category=\"4,\"\r\n[Files]")
            );
            assert_eq!(value(&edited, "notes").unwrap(), "one\ntwo\r\\three");
            assert_eq!(value(&edited, "category").unwrap(), "4,");
            assert_eq!(update(&edited, &[("notes", "one\ntwo\r\\three")]), edited);
        }
    }

    #[test]
    fn saved_fields_round_trip_without_touching_other_sections() {
        let (home, path) = fixture();
        fs::write(&path, "[Other]\nversion=unrelated").unwrap();
        for note in ["first", "  spaced  ", "@ByteArray(literal)", "a;b,\"c\"", "new\nline", ""] {
            let updates = [("notes", note), ("version", "1.2"), ("category", "2,")];
            write_general_keys(&home, None, "Example", &updates, false).unwrap();
            let text = load(&home, "Example").unwrap();
            assert!(text.starts_with("[Other]\nversion=unrelated\n[General]\n"));
            assert!(!text.ends_with('\n'));
            for (k, v) in updates {
                assert_eq!(value(&text, k).as_deref(), Some(v));
            }
        }
        fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn refuses_bad_input_and_mo2_without_truncating() {
        let (home, path) = fixture();
        let save = |mo2| write_general_keys(&home, None, "Example", &[("notes", "abc")], mo2);
        assert!(save(true).is_err());
        assert!(!path.exists());
        for bytes in [vec![0xff], vec![b'x'; LIMIT + 1]] {
            fs::write(&path, &bytes).unwrap();
            assert!(save(false).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
        fs::remove_dir_all(home.root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn refuses_links_at_every_level() {
        let (home, path) = fixture();
        fs::write(&path, "old").unwrap();
        for item in [&path, &home.mods().join("Example"), &home.mods(), &home.root] {
            let moved = item.with_extension("original");
            fs::rename(item, &moved).unwrap();
            std::os::unix::fs::symlink(&moved, item).unwrap();
            assert!(write_general_keys(&home, None, "Example", &[("notes", "new")], false).is_err());
            fs::remove_file(item).unwrap();
            fs::rename(moved, item).unwrap();
        }
        assert_eq!(fs::read_to_string(path).unwrap(), "old");
        fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn records_install_filename_and_version() {
        let (home, path) = fixture();
        let root = home.root.join("package");
        fs::create_dir_all(root.join("fomod")).unwrap();
        fs::write(root.join("fomod/info.xml"), "<fomod><Version>1.23</Version></fomod>").unwrap();
        let version = install_version(&home.mods(), "Example", &root);
        record_install(&home, None, "Example", Path::new("downloads/test.zip"), version.as_deref()).unwrap();
        let text = fs::read_to_string(path).unwrap();
        assert_eq!(value(&text, "installationFile").unwrap(), "test.zip");
        assert_eq!(value(&text, "version").unwrap(), "1.23");
        assert_eq!(install_version(&home.mods(), "Example", &home.root).as_deref(), Some("1.23"));
        fs::remove_file(root.join("fomod/info.xml")).unwrap();
        fs::write(
            root.join("fomod/ModuleConfig.xml"),
            r#"<config><moduleName version="2.0">Title</moduleName></config>"#,
        )
        .unwrap();
        assert_eq!(install_version(&home.mods(), "Example", &root).as_deref(), Some("2.0"));
        fs::remove_dir_all(home.root).unwrap();
    }
}
