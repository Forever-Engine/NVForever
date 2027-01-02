//! Save snapshots and archive visibility for the Mods page.
use super::*;
use std::{collections::BTreeSet, fs, io::Write, time::SystemTime};

#[derive(Default)]
pub(in crate::app) struct Browser {
    pub save_query: String,
    pub confirm: Option<PathBuf>,
    pub query: String,
    pub status: Status,
    pub sort: Sort,
    pub descending: bool,
    pub hidden: HiddenDownloads,
}

#[derive(Default)]
pub(in crate::app) struct HiddenDownloads(Option<Result<BTreeSet<String>, String>>);

#[derive(Default, PartialEq, Eq, Copy, Clone, Debug)]
pub(in crate::app) enum Status {
    #[default]
    All,
    Installed,
    Uninstalled,
    Hidden,
}
#[derive(Default, PartialEq, Eq, Copy, Clone, Debug)]
pub(in crate::app) enum Sort {
    #[default]
    Name,
    Size,
    Date,
}

pub(in crate::app) struct Archive {
    pub name: String,
    pub size: u64,
    pub date: Option<SystemTime>,
}

impl Browser {
    pub fn visible(&self, files: &[Archive], installed: &HashMap<String, &str>) -> Vec<usize> {
        let query = self.query.to_lowercase();
        let mut rows: Vec<_> = files
            .iter()
            .enumerate()
            .filter_map(|(i, file)| {
                let hidden = self.hidden.contains(&file.name);
                let matches = match self.status {
                    Status::All => !hidden,
                    Status::Installed => !hidden && installed.contains_key(&file.name.to_ascii_lowercase()),
                    Status::Uninstalled => !hidden && !installed.contains_key(&file.name.to_ascii_lowercase()),
                    Status::Hidden => hidden,
                };
                (matches && (query.is_empty() || file.name.to_lowercase().contains(&query))).then_some(i)
            })
            .collect();
        // The directory snapshot is already in name order.
        match self.sort {
            Sort::Name => {}
            Sort::Size => rows.sort_by_key(|&i| files[i].size),
            Sort::Date => rows.sort_by_key(|&i| files[i].date),
        }
        if self.descending {
            rows.reverse();
        }
        rows
    }
}

impl NewestSave {
    pub(super) fn matches_query(&self, query: &str) -> bool {
        query.is_empty()
            || self.name.to_lowercase().contains(query)
            || self.detail.to_lowercase().contains(query)
            || self
                .path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase()
                .contains(query)
            || self.plugins.iter().any(|name| name.to_lowercase().contains(query))
    }
}

pub(in crate::app) fn save_snapshot(dir: &Path, previous: Vec<NewestSave>) -> Vec<NewestSave> {
    let mut cache: HashMap<_, _> = previous.into_iter().map(|s| (s.path.clone(), s)).collect();
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut saves: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension()? != fnv_save::EXTENSION {
                return None;
            }
            let meta = fs::symlink_metadata(&path).ok().filter(|m| m.is_file())?;
            let stamp = (meta.modified().ok(), meta.len());
            if let Some(old) = cache.remove(&path).filter(|s| stamp.0.is_some() && s.stamp == stamp) {
                return Some(old);
            }
            let file = fnv_save::read_header(&path).ok()?;
            let hd = file.header;
            let shot = (!file.shot.is_empty()).then(|| Arc::from(file.shot));
            let name = if hd.player_name.is_empty() {
                path.file_stem()?.to_string_lossy().into_owned()
            } else {
                hd.player_name
            };
            let mut parts = vec![format!("Level {}", hd.level)];
            parts.extend(shown_place(&hd.location).map(str::to_string));
            parts.push(format!("{:.0} h played", hd.play_seconds / 3600.0));
            Some(NewestSave {
                path,
                name,
                detail: parts.join(" · "),
                shot,
                stamp,
                saved: hd.saved_unix,
                plugins: hd.plugins.into_iter().map(|p| p.name).collect(),
            })
        })
        .collect();
    saves.sort_by(|a, b| b.saved.cmp(&a.saved).then_with(|| a.path.cmp(&b.path)));
    saves
}

#[derive(Debug, PartialEq)]
enum Availability {
    Active,
    Disabled,
    Missing,
}

fn diff<'a>(saved: &'a [String], list: &fnv_install::plugins::PluginList) -> Vec<(&'a str, Availability)> {
    let current: HashMap<_, _> = list.entries.iter().map(|e| (e.name.to_ascii_lowercase(), e.active)).collect();
    saved
        .iter()
        .map(|name| {
            let state = match current.get(&name.to_ascii_lowercase()) {
                Some(true) => Availability::Active,
                Some(false) => Availability::Disabled,
                None => Availability::Missing,
            };
            (name.as_str(), state)
        })
        .collect()
}

pub(super) fn plugin_details(ui: &mut egui::Ui, saved: &[String], list: Option<&fnv_install::plugins::PluginList>) {
    ui.strong(format!("{} saved plugins", saved.len()));
    if let Some(list) = list {
        for (name, state) in diff(saved, list) {
            match state {
                Availability::Active => {
                    ui.label(name);
                }
                Availability::Disabled => {
                    ui.colored_label(theme::p().accent_text, format!("Disabled · {name}"));
                }
                Availability::Missing => {
                    ui.colored_label(theme::p().bad, format!("Missing · {name}"));
                }
            }
        }
    } else {
        ui.label("Current plugin list unavailable");
        for name in saved {
            ui.label(name);
        }
    }
}

// Check the spelling as well as the resolved location. Refuse dangling links
// too, including links at the home root or a channel's parent saves folder.
pub(super) fn writable(path: &Path, game: Option<&GameInstall>, mo2: bool) -> Result<(), String> {
    if mo2 {
        return Err("Read-only under Mod Organizer 2".into());
    }
    if App::under_original_documents(path) || path.components().any(|c| c == std::path::Component::ParentDir) {
        return Err(format!("Protected path: {}", path.display()));
    }
    guard_write(path, game).map_err(|e| e.to_string())?;
    for part in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        match fs::symlink_metadata(part) {
            Ok(m) => {
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if m.file_attributes() & 0x400 != 0 {
                        return Err(format!("Reparse point: {}", part.display()));
                    }
                }
                if m.is_symlink() {
                    return Err(format!("Symbolic link: {}", part.display()));
                }
                if part == path && !m.is_file() {
                    return Err(format!("Expected a file: {}", path.display()));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    let real = resolve_existing(path).ok_or("Cannot resolve the destination")?;
    if App::under_original_documents(&real) || game.is_some_and(|g| dir_is_under(&real, &g.root)) {
        return Err(format!("Protected location: {}", real.display()));
    }
    guard_write(&real, game).map_err(|e| e.to_string())
}

pub(super) fn ensure_downloads(dir: &Path, game: Option<&GameInstall>, mo2: bool) -> Result<(), String> {
    if dir.is_dir() {
        return Ok(());
    }
    writable(&dir.join("archive"), game, mo2)?;
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))
}

pub(super) fn delete_save(dir: &Path, save: &NewestSave, game: Option<&GameInstall>, mo2: bool) -> Result<(), String> {
    let path = &save.path;
    if path.parent() != Some(dir) || path.extension().is_none_or(|ext| ext != fnv_save::EXTENSION) {
        return Err("Expected a launcher save".into());
    }
    writable(path, game, mo2)?;
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() || save.stamp.0.is_none() || save.stamp != (meta.modified().ok(), meta.len()) {
        return Err("Save changed. Reload before deleting.".into());
    }
    trash::delete(path).map_err(|e| e.to_string())
}

const HIDDEN: &str = "downloads-hidden.txt";

fn read_hidden(path: &Path, game: Option<&GameInstall>) -> Result<BTreeSet<String>, String> {
    writable(path, game, false)?;
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(e) => return Err(e.to_string()),
    };
    // A leading backslash quotes a literal comment marker or backslash.
    Ok(text
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            line.strip_prefix('\\')
                .filter(|rest| rest.starts_with(['#', '\\']))
                .unwrap_or(line)
                .to_owned()
        })
        .collect())
}

impl HiddenDownloads {
    pub fn load(&mut self, root: &Path, game: Option<&GameInstall>) {
        self.0 = Some(read_hidden(&root.join(HIDDEN), game));
    }

    pub fn contains(&self, name: &str) -> bool {
        matches!(&self.0,Some(Ok(names)) if names.contains(name))
    }

    pub fn error(&self) -> Option<&str> {
        self.0.as_ref()?.as_ref().err().map(String::as_str)
    }

    pub fn toggle(&mut self, root: &Path, name: &str, game: Option<&GameInstall>, mo2: bool) -> Result<(), String> {
        let names = self.0.as_mut().ok_or("Reload Downloads first")?.as_mut().map_err(|e| e.clone())?;
        if name.contains(['\r', '\n']) || name.is_empty() {
            return Err("Invalid archive name".into());
        }
        let path = root.join(HIDDEN);
        writable(&path, game, mo2)?;
        if read_hidden(&path, game)? != *names {
            return Err("Hidden archives changed. Reload Downloads first.".into());
        }
        let mut next = names.clone();
        if !next.remove(name) {
            next.insert(name.to_owned());
        }
        let temp = root.join(format!("{HIDDEN}.{}.tmp", uuid::Uuid::new_v4()));
        writable(&temp, game, mo2)?;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|e| e.to_string())?;
        let result = (|| -> Result<(), String> {
            for entry in &next {
                let escape = if entry.starts_with(['#', '\\']) { "\\" } else { "" };
                writeln!(file, "{escape}{entry}").map_err(|e| e.to_string())?;
            }
            file.sync_all().map_err(|e| e.to_string())?;
            drop(file);
            if read_hidden(&path, game)? != *names {
                return Err("Hidden archives changed. Reload Downloads first.".into());
            }
            fs::rename(&temp, &path).map_err(|e| e.to_string())
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result?;
        *names = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        let root = std::env::temp_dir().join(format!("nvf-browser-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        root
    }

    #[test]
    fn saved_plugins_compare_case_insensitively() {
        use Availability::*;
        let list = fnv_install::plugins::PluginList::parse("A.esm\n*B.esp\n");
        let saved = ["a.ESM".into(), "b.ESP".into(), "absent.esp".into()];
        assert_eq!(
            diff(&saved, &list),
            [("a.ESM", Disabled), ("b.ESP", Active), ("absent.esp", Missing)]
        );
    }

    #[test]
    fn archive_filters_and_order() {
        let files = ["Alpha.zip", "beta.zip", "other.7z"].map(|name| Archive {
            name: name.into(),
            size: if name == "beta.zip" { 1 } else { 2 },
            date: (name == "Alpha.zip").then_some(SystemTime::UNIX_EPOCH),
        });
        let installed = HashMap::from([("alpha.zip".into(), "Alpha")]);
        let mut view = Browser::default();
        view.hidden.0 = Some(Ok(BTreeSet::from(["other.7z".into()])));
        assert_eq!(view.visible(&files, &installed), [0, 1]);
        view.sort = Sort::Size;
        assert_eq!(view.visible(&files, &installed), [1, 0]);
        view.sort = Sort::Date;
        view.descending = true;
        assert_eq!(view.visible(&files, &installed), [0, 1]);
        view.status = Status::Installed;
        assert_eq!(view.visible(&files, &installed), [0]);
        view.status = Status::Uninstalled;
        assert_eq!(view.visible(&files, &installed), [1]);
        view.status = Status::Hidden;
        assert_eq!(view.visible(&files, &installed), [2]);
        view.query = "ZIP".into();
        assert!(view.visible(&files, &installed).is_empty());
    }

    #[test]
    fn hidden_names_round_trip_and_fail_closed() {
        let root = scratch();
        let path = root.join(HIDDEN);
        let mut state = HiddenDownloads::default();
        state.load(&root, None);
        assert!(state.toggle(&root, "test", None, true).is_err());
        assert!(!path.exists());
        for name in ["#comment", r"\archive", " spaced "] {
            state.toggle(&root, name, None, false).unwrap();
            state.load(&root, None);
            assert!(state.contains(name));
        }
        state.toggle(&root, "#comment", None, false).unwrap();
        assert!(!state.contains("#comment"));
        fs::write(&path, "external.zip\n").unwrap();
        assert!(state.toggle(&root, "new", None, false).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "external.zip\n");
        fs::write(&path, [255]).unwrap();
        state.load(&root, None);
        assert!(state.error().is_some());
        assert!(state.toggle(&root, "new", None, false).is_err());
        assert_eq!(fs::read(&path).unwrap(), [255]);
        fs::remove_file(&path).unwrap();
        assert!(state.toggle(&root, "new", None, false).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn neither_home_nor_list_may_be_a_link() {
        use std::os::unix::fs::symlink;
        let root = scratch();
        let home = root.join("home");
        fs::create_dir(&home).unwrap();
        symlink(&home, root.join("alias")).unwrap();
        let mut state = HiddenDownloads::default();
        state.load(&root.join("alias"), None);
        assert!(state.error().is_some());
        state.load(&home, None);
        symlink(root.join("absent"), home.join(HIDDEN)).unwrap();
        assert!(state.toggle(&home, "test", None, false).is_err());
        state.load(&home, None);
        assert!(state.error().is_some());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn deletion_refuses_protected_and_replaced_saves() {
        let root = scratch();
        let game = GameInstall {
            root: root.clone(),
            data: root.join("Data"),
        };
        let path = root.join("one.nvfsave");
        let header = fnv_save::SaveHeader::new(fnv_save::SaveKind::Manual);
        fnv_save::write(&path, &header, &[1], &[], false).unwrap();
        let mut saves = save_snapshot(&root, Vec::new());
        saves[0].name = "cached".into();
        let mut save = save_snapshot(&root, saves).pop().unwrap();
        assert_eq!(save.name, "cached");
        assert!(delete_save(&root, &save, None, true).is_err());
        assert!(delete_save(&root, &save, Some(&game), false).is_err());
        fs::write(&path, b"changed").unwrap();
        assert!(delete_save(&root, &save, None, false).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"changed");
        let docs = root.join("Documents").join("My Games").join("FalloutNV").join("saves");
        save.path = docs.join("one.nvfsave");
        assert!(writable(&save.path, None, false).is_err());
        assert!(delete_save(&docs, &save, None, false).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
