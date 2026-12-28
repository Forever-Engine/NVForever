use std::{path::{Path,PathBuf},sync::OnceLock};
/// The folders that carry the player's account name, from the home folder: the home
/// folder itself, and with `mounts` (off Windows) where the desktop mounts removable
/// drives under that name, `/run/media/<user>` and `/media/<user>` (a game on such a
/// drive names the player in every path). The one list behind [`redact`], the reports'
/// redaction and the signal handler's (`native_crash_unix`), so the three hide the same
/// (#3152). Empty for a home that is a root or a drive (`/`, `C:`): it would hide every
/// path. The user name is the home folder's last part.
pub fn name_folders(home: &str, mounts: bool) -> Vec<String> {
    let home = home.trim_end_matches(['\\', '/']);
    if home.len() <= 3 {
        return Vec::new();
    }
    let mut v = vec![home.to_string()];
    let user = home.rsplit('/').next().unwrap_or("");
    if mounts && !user.is_empty() {
        v.push(format!("/run/media/{user}"));
        v.push(format!("/media/{user}"));
    }
    v
}

/// [`name_folders`] of this run's home (`USERPROFILE` on Windows, `HOME` elsewhere) and
/// what they are written as in logs. Read once.
fn hidden_folders() -> &'static (Vec<String>, &'static str) {
    static HIDDEN: OnceLock<(Vec<String>, &'static str)> = OnceLock::new();
    HIDDEN.get_or_init(|| {
        let (var, shown) = if cfg!(windows) { ("USERPROFILE", "%USERPROFILE%") } else { ("HOME", "~") };
        (std::env::var(var).map(|home| name_folders(&home, !cfg!(windows))).unwrap_or_default(), shown)
    })
}

/// `text` with the player's home folder replaced (see the module's Privacy note), and off
/// Windows the removable-drive mounts under the player's name.
pub fn redact(text: &str) -> std::borrow::Cow<'_, str> {
    let (folders, shown) = hidden_folders();
    redact_folders(text, folders, shown)
}

pub fn redact_folders<'a>(text: &'a str, folders: &[String], shown: &str) -> std::borrow::Cow<'a, str> {
    let mut out = std::borrow::Cow::Borrowed(text);
    for folder in folders {
        if let std::borrow::Cow::Owned(changed) = redact_folder(&out, folder, shown) {
            out = std::borrow::Cow::Owned(changed);
        }
    }
    out
}

/// `text` with every `folder` in it written as `shown`: letters in any case (Windows paths
/// are not case sensitive) and `\` and `/` alike, a run of them counting as one separator
/// (a path printed with `{:?}` doubles its backslashes: `C:\\Users\\Alex`); only where the
/// folder name ends (at a separator or a non-name character), so `C:\Users\Al` leaves
/// `C:\Users\Alex` alone.
pub fn redact_folder<'a>(text: &'a str, folder: &str, shown: &str) -> std::borrow::Cow<'a, str> {
    let sep = |c: u8| matches!(c, b'\\' | b'/');
    let (t, f) = (text.as_bytes(), folder.as_bytes());
    if f.is_empty() || (f.iter().any(|&c| sep(c)) && !t.iter().any(|&c| sep(c))) {
        return std::borrow::Cow::Borrowed(text);
    }
    // Where a match of `folder` that starts at `i` ends in `text`, if there is one.
    let match_at = |i: usize| -> Option<usize> {
        let (mut ti, mut fi) = (i, 0);
        while fi < f.len() {
            if sep(f[fi]) {
                if !t.get(ti).is_some_and(|&c| sep(c)) {
                    return None;
                }
                while fi < f.len() && sep(f[fi]) {
                    fi += 1;
                }
                while ti < t.len() && sep(t[ti]) {
                    ti += 1;
                }
            } else {
                if !t.get(ti).is_some_and(|c| c.eq_ignore_ascii_case(&f[fi])) {
                    return None;
                }
                ti += 1;
                fi += 1;
            }
        }
        Some(ti)
    };
    let mut out: Option<String> = None;
    let (mut i, mut copied) = (0, 0);
    while i < t.len() {
        let found = match_at(i).filter(|&end| {
            let ends = t.get(end).is_none_or(|&c| !(c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-') || c >= 0x80));
            ends && text.is_char_boundary(i) && text.is_char_boundary(end)
        });
        match found {
            Some(end) => {
                let o = out.get_or_insert_with(|| String::with_capacity(text.len()));
                o.push_str(&text[copied..i]);
                o.push_str(shown);
                i = end;
                copied = i;
            }
            None => i += 1,
        }
    }
    match out {
        Some(mut o) => {
            o.push_str(&text[copied..]);
            std::borrow::Cow::Owned(o)
        }
        None => std::borrow::Cow::Borrowed(text),
    }
}

/// The logs folder in NVForever's home, created; `None` (with the reason) when there is
/// no home or it may not be written there.
pub fn logs_dir(data: &Path) -> Result<PathBuf, String> {
    let root = fnv_install::EngineHome::default_root().ok_or("no NVForever home folder (set NVFOREVER_HOME)")?;
    let dir = fnv_install::EngineHome::new(root).logs();
    let game = fnv_install::GameInstall::open(data).ok();
    fnv_install::guard_write(&dir, game.as_ref()).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(dir)
}

/// Days since 1970-01-01 to (year, month, day), proleptic Gregorian (H. Hinnant's
/// `civil_from_days`).
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// A UTC time stamp for file names, `YYYYMMDD-HHMMSS`.
pub fn stamp(unix_secs: u64) -> String {
    let (days, secs) = ((unix_secs / 86_400) as i64, unix_secs % 86_400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

/// The files named `<prefix>…<ext>` to delete so that `keep` remain, given the names in
/// the folder: they sort by their time stamp, oldest first.
pub fn old_files(names: &[String], prefix: &str, ext: &str, keep: usize) -> Vec<String> {
    let mut logs: Vec<&String> = names.iter().filter(|n| n.starts_with(prefix) && n.ends_with(ext)).collect();
    logs.sort();
    let n = logs.len().saturating_sub(keep);
    logs.into_iter().take(n).cloned().collect()
}
