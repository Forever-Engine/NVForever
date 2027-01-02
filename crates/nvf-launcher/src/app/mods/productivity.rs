//! Bulk actions use canonical priorities and folder names, independent of view indices.
use super::super::*;
use crate::mod_select::ModSelection;
use std::fs;
use std::io::{self, Read, Write};

pub(super) enum Action {
    Top,
    Bottom,
    Priority(usize),
    Separator(usize),
    Color(Option<[u8; 3]>),
}

pub(super) fn read_only() -> bool {
    mods_warning::mo2_start(fnv_install::mo2::usvfs_loaded(), std::env::args_os().skip(1))
}

fn select_all_visible(selection: &mut ModSelection, visible: &[&str]) {
    selection.selected = visible.iter().copied().map(str::to_owned).collect();
    selection.anchor = visible.first().map(|name| name.to_string());
}

fn invert_selection(selection: &mut ModSelection, visible: &[&str]) {
    for &name in visible {
        if !selection.selected.remove(name) {
            selection.selected.insert(name.to_owned());
        }
    }
    selection.anchor = visible
        .iter()
        .find(|name| selection.contains(name))
        .map(|name| name.to_string());
}

// Extract in list order. Priorities count only mods, while a separator identifies a
// gap in the original list. Restore locked slots just as reorder_mods does.
fn send_to(rows: &[ModRow], selection: &ModSelection, target: Action) -> Vec<ModRow> {
    let moving = |row: &ModRow| !row.separator && !row.locked && selection.contains(&row.name);
    let (block, mut rest): (Vec<_>, Vec<_>) = rows.iter().cloned().partition(moving);
    let gap = match target {
        Action::Top => 0,
        Action::Bottom => rest.len(),
        Action::Priority(p) => rest
            .iter()
            .enumerate()
            .filter(|(_, r)| !r.separator)
            .nth(p)
            .map_or(rest.len(), |(i, _)| i),
        Action::Separator(i) if rows.get(i).is_some_and(|r| r.separator) => {
            rows[..=i].iter().filter(|r| !moving(r)).count()
        }
        _ => return rows.to_vec(),
    };
    rest.splice(gap..gap, block);
    let mut free = rest.into_iter().filter(|r| !r.locked);
    rows.iter()
        .map(|r| {
            if r.locked {
                r.clone()
            } else {
                free.next().expect("same number of unlocked rows")
            }
        })
        .collect()
}

const PALETTE: [(&str, [u8; 3]); 9] = [
    ("Red", [214, 76, 76]),
    ("Orange", [229, 139, 61]),
    ("Gold", [225, 189, 67]),
    ("Green", [99, 179, 106]),
    ("Teal", [53, 174, 163]),
    ("Blue", [74, 140, 222]),
    ("Violet", [155, 110, 217]),
    ("Rose", [213, 108, 158]),
    ("Slate", [123, 140, 159]),
];

pub(super) fn menu(
    ui: &mut egui::Ui,
    rows: &[ModRow],
    index: usize,
    allow_drag: bool,
    action: &mut Option<(usize, Action)>,
) {
    let readonly = read_only();
    let mut item = |ui: &mut egui::Ui, label: &str, choice| {
        if ui.add(theme::button(theme::Kind::Regular, label)).clicked() {
            *action = Some((index, choice));
            ui.close();
        }
    };
    if rows[index].separator {
        ui.add_enabled_ui(!readonly, |ui| {
            theme::menu_button(ui, "Set color…", |ui| {
                for (name, [r, g, b]) in PALETTE {
                    ui.horizontal(|ui| {
                        ui.colored_label(Color32::from(egui::Rgba::from_srgba_unmultiplied(r, g, b, 255)), "■");
                        item(ui, name, Action::Color(Some([r, g, b])));
                    });
                }
                item(ui, "Default / Clear", Action::Color(None));
            });
        });
        return;
    }
    ui.add_enabled_ui(allow_drag && !readonly && !rows[index].locked, |ui| {
        theme::menu_button(ui, "Send to…", |ui| {
            item(ui, "Top", Action::Top);
            item(ui, "Bottom", Action::Bottom);
            theme::menu_button(ui, "Priority…", |ui| {
                let id = ui.scope_id().with(index);
                let mut priority = ui.data_mut(|d| d.get_temp::<usize>(id)).unwrap_or(0);
                let max = rows.iter().filter(|r| !r.separator).count().saturating_sub(1);
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut priority).range(0..=max));
                    ui.data_mut(|d| d.insert_temp(id, priority));
                    item(ui, "Move", Action::Priority(priority));
                });
            });
            theme::menu_button(ui, "Separator…", |ui| {
                egui::ScrollArea::vertical().max_height(260.).show(ui, |ui| {
                    for (i, row) in rows.iter().enumerate().filter(|(_, r)| r.separator) {
                        item(ui, &row.name, Action::Separator(i));
                    }
                });
            });
        });
    })
    .response
    .on_disabled_hover_text("Requires an unlocked mod and unfiltered ascending priority outside MO2.");
}

impl App {
    pub(super) fn productivity_action(&mut self, index: usize, action: Action, allow_drag: bool) {
        match action {
            Action::Color(color) => self.set_separator_color(index, color),
            _ if allow_drag && !read_only() => {
                let next = send_to(&self.mod_rows, &self.mod_selected, action);
                self.commit_mod_move(next);
            }
            _ => {}
        }
    }

    pub(super) fn select_visible(&mut self, ui: &mut egui::Ui, visible: &[usize], invert: bool) {
        if invert {
            invert_selection(
                &mut self.mod_selected,
                &crate::mods_table::visible_mod_names(&self.mod_rows, visible),
            );
        } else if ui.is_enabled()
            && !ui.ctx().text_edit_focused()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::A))
        {
            select_all_visible(
                &mut self.mod_selected,
                &crate::mods_table::visible_mod_names(&self.mod_rows, visible),
            );
        }
    }

    pub(super) fn set_separator_color(&mut self, index: usize, color: Option<[u8; 3]>) {
        let Some(home) = &self.home else { return };
        let name = self.mod_rows[index].name.clone();
        match write_color(home, &name, color, self.game().as_ref(), read_only()) {
            Ok(()) => {
                self.mod_rows[index].colour = color;
                self.mods_dirty = true;
                if let Some(old) = self
                    .drag_undo
                    .as_mut()
                    .and_then(|rows| rows.iter_mut().find(|r| r.separator && r.name == name))
                {
                    old.colour = color;
                }
            }
            Err(e) => self.message = Some((format!("Could not save separator color: {e}"), true)),
        }
    }
}

const LIMIT: u64 = 256 * 1024;

fn parse_color(value: &str) -> Option<[u8; 3]> {
    let value = value.trim().trim_matches('"');
    if let Some(hex) = value.strip_prefix('#') {
        let [_, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
        return (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then_some([r, g, b]);
    }
    let (kind, body) = value.strip_suffix(')')?.split_once('(')?;
    let components = body
        .split(',')
        .map(|s| s.trim().parse::<u8>())
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    match (kind, components.as_slice()) {
        ("rgb", [r, g, b]) | ("rgba", [r, g, b, _]) => Some([*r, *g, *b]),
        _ => None,
    }
}

// Only edit General/color. Keep the BOM, unrelated lines and their line endings.
fn edit_ini(text: &str, color: Option<[u8; 3]>) -> String {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = String::new();
    let mut general = false;
    let mut entry = color.map(|[r, g, b]| format!("color=rgba({r}, {g}, {b}, 255){newline}"));
    if text.starts_with('\u{feff}') {
        out.push('\u{feff}');
    }
    for line in text.trim_start_matches('\u{feff}').split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            general = trimmed.eq_ignore_ascii_case("[General]");
        }
        if general
            && trimmed
                .split_once('=')
                .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case("color"))
        {
            continue;
        }
        out.push_str(line);
        if general {
            if let Some(value) = entry.take() {
                if !line.ends_with('\n') {
                    out.push_str(newline);
                }
                out.push_str(&value);
            }
        }
    }
    if let Some(value) = entry {
        if !text.is_empty() && !out.ends_with('\n') {
            out.push_str(newline);
        }
        out.push_str(&format!("[General]{newline}{value}"));
    }
    if !text.is_empty() && !text.ends_with('\n') && out.ends_with(newline) {
        out.truncate(out.len() - newline.len());
    }
    out
}

fn check_path(path: &Path, dir: bool) -> io::Result<bool> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("Reparse point in separator path"));
        }
    }
    if meta.is_symlink() || (dir && !meta.is_dir()) || (!dir && !meta.is_file()) {
        return Err(io::Error::other(format!("Invalid separator path: {}", path.display())));
    }
    Ok(true)
}

fn metadata_path(home: &EngineHome, name: &str, create: bool, game: Option<&GameInstall>) -> io::Result<PathBuf> {
    if name.is_empty() || name.contains(['/', '\\', ':', '\0']) {
        return Err(io::Error::other("Invalid separator name"));
    }
    let mods = home.mods();
    let dir = mods.join(format!("{name}_separator"));
    let path = dir.join("meta.ini");
    for parent in [&home.root, &mods, &dir] {
        if !check_path(parent, true)? && create {
            guard_write(parent, game).map_err(io::Error::other)?;
            fs::create_dir(parent)?;
        }
    }
    check_path(&path, false)?;
    Ok(path)
}

fn read_ini(path: &Path) -> io::Result<String> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(String::new()),
        Err(e) => return Err(e),
    };
    let mut text = String::new();
    file.take(LIMIT + 1).read_to_string(&mut text)?;
    if text.len() as u64 > LIMIT {
        return Err(io::Error::other("meta.ini exceeds 256 KiB"));
    }
    Ok(text)
}

pub(in crate::app) fn load_colors(home: &EngineHome, rows: &mut [ModRow]) {
    for row in rows.iter_mut().filter(|r| r.separator) {
        let Ok(path) = metadata_path(home, &row.name, false, None) else {
            continue;
        };
        let Ok(text) = read_ini(&path) else { continue };
        if let Some(value) = ini_get(text.trim_start_matches('\u{feff}'), "General", "color") {
            row.colour = parse_color(&value);
        }
    }
}

fn write_color(
    home: &EngineHome,
    name: &str,
    color: Option<[u8; 3]>,
    game: Option<&GameInstall>,
    readonly: bool,
) -> io::Result<()> {
    if readonly {
        return Err(io::Error::other("Read-only under MO2"));
    }
    let path = metadata_path(home, name, color.is_some(), game)?;
    guard_write(&path, game).map_err(io::Error::other)?;
    let old = read_ini(&path)?;
    let new = edit_ini(&old, color);
    if new == old {
        return Ok(());
    }
    if new.len() as u64 > LIMIT {
        return Err(io::Error::other("meta.ini would exceed 256 KiB"));
    }
    let tmp = path.with_file_name(format!("meta.ini.{}.tmp", uuid::Uuid::new_v4()));
    guard_write(&tmp, game).map_err(io::Error::other)?;
    let mut file = fs::File::options().write(true).create_new(true).open(&tmp)?;
    let result = (|| {
        file.write_all(new.as_bytes())?;
        file.sync_all()?;
        drop(file);
        metadata_path(home, name, false, game)?;
        fs::rename(&tmp, &path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<ModRow> {
        vec![
            ModRow::module("a", true),
            ModRow::divider("s"),
            ModRow::module("b", true),
            ModRow::module("c", false),
            ModRow::divider("t"),
            ModRow::module("d", true),
        ]
    }

    fn moved(names: &[&str], action: Action) -> String {
        let mut selection = ModSelection::default();
        select_all_visible(&mut selection, names);
        send_to(&rows(), &selection, action)
            .into_iter()
            .map(|r| r.name)
            .collect()
    }

    #[test]
    fn send_to_top() {
        assert_eq!(moved(&["c"], Action::Top), "casbtd");
        assert_eq!(moved(&["d", "b", "s"], Action::Top), "bdasct");
    }

    #[test]
    fn send_to_bottom() {
        assert_eq!(moved(&["b"], Action::Bottom), "asctdb");
        assert_eq!(moved(&["c", "a"], Action::Bottom), "sbtdac");
    }

    #[test]
    fn send_to_priority() {
        assert_eq!(moved(&["d"], Action::Priority(1)), "asdbct");
        assert_eq!(moved(&["d", "a"], Action::Priority(1)), "sbadct");
        assert_eq!(moved(&["b", "a"], Action::Priority(3)), "sctdab");
    }

    #[test]
    fn send_to_separator() {
        assert_eq!(moved(&["a"], Action::Separator(4)), "sbctad");
        assert_eq!(moved(&["d", "a"], Action::Separator(1)), "sadbct");
    }

    #[test]
    fn locked_rows_keep_their_slot() {
        let mut list = rows();
        list[2].locked = true;
        let mut selection = ModSelection::default();
        select_all_visible(&mut selection, &["b", "d"]);
        let result = send_to(&list, &selection, Action::Top);
        assert_eq!(result[2], list[2]);
        assert_eq!(result[0].name, "d");
    }

    #[test]
    fn select_and_invert_only_visible_mods() {
        let list = rows();
        let names = crate::mods_table::visible_mod_names(&list, &[1, 2, 3, 4]);
        let mut selection = ModSelection::default();
        select_all_visible(&mut selection, &names);
        assert_eq!(selection.len(), 2);
        assert_eq!(selection.anchor.as_deref(), Some("b"));
        invert_selection(&mut selection, &["c", "d"]);
        assert!(selection.contains("b") && selection.contains("d"));
        assert!(!selection.contains("c"));
    }

    #[test]
    fn color_formats() {
        for value in ["rgba(1, 2, 255, 80)", "#0102fF", "rgb(1,2,255)"] {
            assert_eq!(parse_color(value), Some([1, 2, 255]));
        }
        for value in ["rgba(0,0,0,300)", "#fff", "rgb(0,1)", "rgba(1,2,3)"] {
            assert_eq!(parse_color(value), None);
        }
    }

    fn fixture() -> EngineHome {
        EngineHome::new(std::env::temp_dir().join(format!("nvf-separator-{}", uuid::Uuid::new_v4())))
    }

    #[test]
    fn preserve_ini_and_clear() {
        let home = fixture();
        let file = metadata_path(&home, "s", true, None).unwrap();
        let original = "\u{feff}[General]\r\n; note\r\nother=x\r\n[Extra]\r\ncolor=blue";
        fs::write(&file, original).unwrap();
        write_color(&home, "s", Some([1, 2, 3]), None, false).unwrap();
        let expected = original.replace("; note", "color=rgba(1, 2, 3, 255)\r\n; note");
        assert_eq!(fs::read_to_string(&file).unwrap(), expected);
        let mut list = rows();
        load_colors(&home, &mut list);
        assert_eq!(list[1].colour, Some([1, 2, 3]));
        write_color(&home, "s", None, None, false).unwrap();
        assert_eq!(fs::read_to_string(file).unwrap(), original);
        fs::remove_dir_all(home.root).unwrap();
    }

    #[test]
    fn mo2_and_invalid_files_refused() {
        let home = fixture();
        let color = Some([11, 22, 33]);
        let mo2 = mods_warning::mo2_start(false, ["--mo2".into()].into_iter());
        assert!(write_color(&home, "s", color, None, mo2).is_err());
        assert!(!home.root.exists());
        assert!(write_color(&home, "../bad", color, None, false).is_err());
        let file = metadata_path(&home, "s", true, None).unwrap();
        for data in [vec![255], vec![b'x'; LIMIT as usize + 1]] {
            fs::write(&file, &data).unwrap();
            assert!(write_color(&home, "s", color, None, false).is_err());
            assert_eq!(fs::read(&file).unwrap(), data);
        }
        fs::remove_dir_all(home.root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn refuse_symlinks_at_every_level() {
        use std::os::unix::fs::symlink;
        let home = fixture();
        let destination = fixture();
        let dir = home.mods().join("s_separator");
        let file = dir.join("meta.ini");
        for path in [&home.root, &home.mods(), &dir, &file] {
            symlink(&destination.root, path).unwrap();
            assert!(metadata_path(&home, "s", false, None).is_err());
            assert!(write_color(&home, "s", Some([1, 2, 3]), None, false).is_err());
            fs::remove_file(path).unwrap();
            if path != &file {
                fs::create_dir(path).unwrap();
            }
        }
        fs::remove_dir_all(home.root).unwrap();
    }
}
