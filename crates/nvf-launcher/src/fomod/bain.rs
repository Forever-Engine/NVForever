//! BAIN numbered subpackages and Wrye Bash `wizard.txt` static evaluator (`#7235` M7).
//!
//! Synthesizes standard [`Wizard`] or [`Plan`] values so BAIN packages reuse the existing
//! installer UI, priority ordering, collision/rollback handling, and `--mo2` read-only guard.

use super::*;
use std::io::Read;

const WIZARD_LIMIT: u64 = 512 * 1024;
const MAX_SUBPACKAGES: usize = 256;
const MAX_STEPS: usize = 128;
const MAX_OPTIONS_PER_STEP: usize = 128;
const MAX_TOTAL_ITEMS: usize = 4096;
const MAX_DEPTH: usize = 24;

#[derive(Clone, Debug)]
struct SubPackage {
    /// Original folder name under `root` (e.g. `00 Core`).
    name: String,
    /// Parsed leading numeric prefix (e.g. `0`).
    number: u32,
    /// Relative source path inside `root` (`<name>` or `<name>/Data`).
    source: String,
    /// Priority rank (ascending numeric order -> higher-numbered packages win conflicts).
    priority: i32,
}

fn is_link(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

/// Resolves `rel` under `root`, rejecting symlinks/reparse points on every path component,
/// failing closed on metadata errors, and confirming canonical containment inside `root`.
fn safe_root_file(root: &Path, rel: &str) -> Option<PathBuf> {
    let parsed = rel_path(rel).ok()?;
    if parsed.as_os_str().is_empty() || is_link(root) {
        return None;
    }
    let mut cur = root.to_path_buf();
    for comp in parsed.components() {
        cur.push(comp);
        let meta = std::fs::symlink_metadata(&cur).ok()?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
            if meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                return None;
            }
        }
        #[cfg(not(windows))]
        {
            if meta.file_type().is_symlink() {
                return None;
            }
        }
    }
    if !cur.is_file() {
        return None;
    }
    let canon_root = std::fs::canonicalize(root).ok()?;
    let canon_file = std::fs::canonicalize(&cur).ok()?;
    canon_file.starts_with(&canon_root).then_some(cur)
}

/// Parses a BAIN numbered subpackage prefix: 2+ ASCII digits followed by space, `-`, `_`, or `.`.
fn parse_bain_number(name: &str) -> Option<u32> {
    let bytes = name.as_bytes();
    let mut digits = 0;
    while digits < bytes.len() && bytes[digits].is_ascii_digit() {
        digits += 1;
    }
    if digits < 2 || digits >= bytes.len() {
        return None;
    }
    if !matches!(bytes[digits], b' ' | b'-' | b'_' | b'.') {
        return None;
    }
    name[..digits].parse::<u32>().ok()
}

fn find_wizard_txt(root: &Path) -> Result<Option<PathBuf>, String> {
    if let Some(p) = ci_child(root, "wizard.txt") {
        if is_link(&p) || !p.is_file() {
            return Err("Expected a regular BAIN wizard.txt file.".into());
        }
        return Ok(Some(p));
    }
    for sub in ["BAIN", "Wizard"] {
        if let Some(dir) = ci_child(root, sub) {
            if is_link(&dir) {
                return Err(format!("Refusing to read through symbolic link {}.", dir.display()));
            }
            if dir.is_dir() {
                if let Some(p) = ci_child(&dir, "wizard.txt") {
                    if is_link(&p) || !p.is_file() {
                        return Err("Expected a regular BAIN wizard.txt file.".into());
                    }
                    return Ok(Some(p));
                }
            }
        }
    }
    Ok(None)
}

fn unwrap_bain_root(tree: &Path) -> PathBuf {
    let mut cur = tree.to_path_buf();
    for _ in 0..4 {
        if is_link(&cur) || has_top_files(&cur) || ci_child(&cur, "wizard.txt").is_some() {
            break;
        }
        let kids = subdirs(&cur);
        if kids.len() != 1 {
            break;
        }
        let only = &kids[0];
        let is_numbered = only
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(parse_bain_number)
            .is_some();
        if is_numbered || is_link(only) {
            break;
        }
        cur = only.clone();
    }
    cur
}

fn detect_subpackages(root: &Path) -> Result<Vec<SubPackage>, String> {
    if is_link(root) {
        return Err("Refusing to stage a symlinked BAIN root.".into());
    }
    let Ok(rd) = std::fs::read_dir(root) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        if is_link(&path) {
            continue;
        }
        if !path.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.eq_ignore_ascii_case("fomod") || name.eq_ignore_ascii_case("__macosx") {
            continue;
        }
        let Some(number) = parse_bain_number(name) else {
            continue;
        };
        if rel_path(name).is_err() || name.len() > ITEM_PATH_MAX || !has_game_files(&path) {
            continue;
        }
        // Prefer `<subpkg>/Data` if it exists without top-level game files alongside it.
        let source = if let Some(data_sub) = ci_child(&path, "Data").filter(|p| !is_link(p) && p.is_dir()) {
            if !has_top_files(&path) && has_game_files(&data_sub) {
                let data_name = data_sub.file_name().and_then(|n| n.to_str()).unwrap_or("Data");
                format!("{name}/{data_name}")
            } else {
                name.to_string()
            }
        } else {
            name.to_string()
        };
        out.push(SubPackage {
            name: name.to_string(),
            number,
            source,
            priority: 0,
        });
        if out.len() > MAX_SUBPACKAGES {
            return Err(format!("BAIN archive exceeds the {MAX_SUBPACKAGES} subpackage limit."));
        }
    }
    out.sort_by(|a, b| a.number.cmp(&b.number).then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase())));
    for (idx, pkg) in out.iter_mut().enumerate() {
        pkg.priority = idx as i32;
    }
    Ok(out)
}

fn subpackage_item(pkg: &SubPackage, order: usize) -> Item {
    Item {
        source: pkg.source.clone(),
        destination: String::new(),
        priority: pkg.priority,
        folder: true,
        order,
    }
}

/// Attempts to detect and stage a BAIN package (numbered subpackages and optional `wizard.txt`).
/// Returns `Ok(None)` if `tree` is not a BAIN archive.
pub(super) fn try_stage(
    tree: &Path,
    temp: Option<PathBuf>,
    fallback: &str,
    facts: &Facts,
) -> Result<Option<Staged>, String> {
    let root = unwrap_bain_root(tree);
    if has_top_files(&root) {
        return Ok(None);
    }
    let pkgs = detect_subpackages(&root)?;
    let wizard_path = find_wizard_txt(&root)?;
    let is_bain = pkgs.len() >= 2 || (!pkgs.is_empty() && wizard_path.is_some());
    if !is_bain {
        return Ok(None);
    }

    let folder_name = default_install_name(fallback).unwrap_or_else(|| "mod".into());
    if let Some(wpath) = wizard_path {
        let mut bytes = Vec::new();
        std::fs::File::open(&wpath)
            .and_then(|f| f.take(WIZARD_LIMIT + 1).read_to_end(&mut bytes))
            .map_err(|e| format!("wizard.txt: {e}"))?;
        if bytes.len() > WIZARD_LIMIT as usize {
            return Err("BAIN wizard.txt exceeds 512 KiB.".into());
        }
        let text = match std::str::from_utf8(&bytes) {
            Ok(s) => s,
            Err(_) => {
                return Ok(Some(build_manual_checklist(
                    &root,
                    temp,
                    fallback,
                    folder_name,
                    &pkgs,
                    facts,
                    "BAIN wizard.txt is not valid UTF-8; choose subpackages manually below.".into(),
                )));
            }
        };
        match eval_wizard_txt(text, &root, &pkgs, facts) {
            WizardOutcome::Cancel(reason) => {
                let msg = if reason.is_empty() {
                    "BAIN wizard.txt cancelled the installation.".to_string()
                } else {
                    format!("BAIN wizard.txt cancelled the installation: {reason}")
                };
                return Err(msg);
            }
            WizardOutcome::Unsupported => {
                return Ok(Some(build_manual_checklist(
                    &root,
                    temp,
                    fallback,
                    folder_name,
                    &pkgs,
                    facts,
                    "BAIN wizard.txt used unsupported directives; choose subpackages manually below.".into(),
                )));
            }
            WizardOutcome::Resolved { required, steps, notes } => {
                if steps.is_empty() {
                    if required.is_empty() {
                        return Ok(Some(build_manual_checklist(
                            &root,
                            temp,
                            fallback,
                            folder_name,
                            &pkgs,
                            facts,
                            "BAIN wizard.txt selected no subpackages; choose subpackages manually below.".into(),
                        )));
                    }
                    return Ok(Some(Staged::Plan(Plan {
                        name: folder_name,
                        root,
                        items: required,
                        temp,
                    })));
                }
                let note = if notes.is_empty() {
                    "Statically translated from BAIN wizard.txt.".into()
                } else {
                    notes.join(" ")
                };
                let chosen = initial_choices(&steps, facts);
                let mut wizard = Wizard {
                    title: fallback.into(),
                    folder_name,
                    note,
                    error: None,
                    root,
                    temp,
                    steps,
                    required,
                    patterns: Vec::new(),
                    chosen,
                    at: 0,
                    facts: clone_facts(facts),
                    image: None,
                };
                wizard.keep_images();
                wizard.normalize();
                return Ok(Some(Staged::Wizard(wizard)));
            }
        }
    }

    Ok(Some(build_manual_checklist(
        &root,
        temp,
        fallback,
        folder_name,
        &pkgs,
        facts,
        "BAIN package detected. Higher-numbered subpackages overwrite lower-numbered ones.".into(),
    )))
}

fn clone_facts(facts: &Facts) -> Facts {
    let mut by_name = HashMap::new();
    for (k, v) in &facts.paths.by_name {
        by_name.insert(k.clone(), v.clone());
    }
    Facts {
        active: facts.active.clone(),
        present: facts.present.clone(),
        paths: PathIndex { by_name },
    }
}

fn initial_choices(steps: &[Step], facts: &Facts) -> choices::Choices {
    let mut rows = Vec::with_capacity(steps.len());
    for step in steps {
        let mut groups = Vec::with_capacity(step.groups.len());
        for group in &step.groups {
            let row: Vec<bool> = group
                .plugins
                .iter()
                .map(|plug| {
                    matches!(plug.typed.resolve(&HashMap::new(), facts), Kind::Required | Kind::Recommended)
                        || group.kind == GroupKind::All
                })
                .collect();
            groups.push(row);
        }
        rows.push(groups);
    }
    choices::Choices::new(rows)
}

fn build_manual_checklist(
    root: &Path,
    temp: Option<PathBuf>,
    title: &str,
    folder_name: String,
    pkgs: &[SubPackage],
    facts: &Facts,
    note: String,
) -> Staged {
    let plugins: Vec<Plug> = pkgs
        .iter()
        .enumerate()
        .map(|(idx, pkg)| Plug {
            name: pkg.name.clone(),
            description: format!("Subpackage {} (priority {})", pkg.name, pkg.priority),
            image: None,
            files: vec![subpackage_item(pkg, idx)],
            flags: Vec::new(),
            typed: TypeSpec::Fixed(if pkg.number == 0 { Kind::Recommended } else { Kind::Optional }),
        })
        .collect();
    let steps = vec![Step {
        name: "BAIN Subpackages".into(),
        visible: None,
        groups: vec![Group {
            name: "Select subpackages to install".into(),
            kind: GroupKind::Any,
            plugins,
        }],
    }];
    let chosen = initial_choices(&steps, facts);
    let mut wizard = Wizard {
        title: title.into(),
        folder_name,
        note,
        error: None,
        root: root.to_path_buf(),
        temp,
        steps,
        required: Vec::new(),
        patterns: Vec::new(),
        chosen,
        at: 0,
        facts: clone_facts(facts),
        image: None,
    };
    wizard.normalize();
    Staged::Wizard(wizard)
}

// ---------------------------------------------------------------------------
// Wrye Bash wizard.txt static evaluator
// ---------------------------------------------------------------------------

enum WizardOutcome {
    Resolved {
        required: Vec<Item>,
        steps: Vec<Step>,
        notes: Vec<String>,
    },
    Cancel(String),
    Unsupported,
}

/// Joins `\`-continued lines and strips `;` comments outside string literals.
fn preprocess_lines(source: &str) -> Vec<String> {
    let text = source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut logical = Vec::new();
    let mut buf = String::new();
    for raw in text.lines() {
        let stripped = strip_comment(raw).trim();
        if stripped.is_empty() && buf.is_empty() {
            continue;
        }
        if let Some(cont) = stripped.strip_suffix('\\') {
            buf.push_str(cont.trim_end());
            buf.push(' ');
        } else {
            buf.push_str(stripped);
            let done = std::mem::take(&mut buf);
            let trimmed = done.trim();
            if !trimmed.is_empty() {
                logical.push(trimmed.to_string());
            }
        }
    }
    let tail = buf.trim();
    if !tail.is_empty() {
        logical.push(tail.to_string());
    }
    logical
}

fn strip_comment(line: &str) -> &str {
    let mut in_quote = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quote {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quote = !in_quote;
        } else if ch == ';' && !in_quote {
            return &line[..idx];
        }
    }
    line
}

/// Splits the first keyword and the remainder of a logical `wizard.txt` line.
fn split_keyword(line: &str) -> (&str, &str) {
    let end = line
        .find(|c: char| c.is_whitespace() || c == '(')
        .unwrap_or(line.len());
    (&line[..end], line[end..].trim())
}

/// Parses comma-separated quoted strings (as used by `SelectOne`, `SelectMany`, `Case`, `SelectSubPackage`, `Note`).
fn parse_string_args(mut rest: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    rest = rest.trim();
    while !rest.is_empty() {
        if !rest.starts_with('"') {
            return None;
        }
        let (s, tail) = parse_one_string(rest)?;
        out.push(s);
        rest = tail.trim();
        if let Some(after_comma) = rest.strip_prefix(',') {
            rest = after_comma.trim();
        } else if !rest.is_empty() {
            return None;
        }
    }
    Some(out)
}

fn parse_one_string(input: &str) -> Option<(String, &str)> {
    let mut chars = input.char_indices();
    let (_, first) = chars.next()?;
    if first != '"' {
        return None;
    }
    let mut out = String::new();
    while let Some((idx, ch)) = chars.next() {
        if ch == '\\' {
            let (_, esc) = chars.next()?;
            match esc {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                other => out.push(other),
            }
        } else if ch == '"' {
            return Some((out, &input[idx + 1..]));
        } else {
            out.push(ch);
        }
    }
    None
}

fn find_subpackage<'a>(pkgs: &'a [SubPackage], query: &str) -> Option<&'a SubPackage> {
    let q = query.trim();
    pkgs.iter().find(|p| p.name.eq_ignore_ascii_case(q))
}

fn eval_condition(expr: &str, facts: &Facts) -> Option<bool> {
    let tokens = lex_cond(expr)?;
    let mut pos = 0;
    let val = parse_or(&tokens, &mut pos, facts, 0)?;
    (pos == tokens.len()).then_some(val)
}

#[derive(Debug, PartialEq, Eq)]
enum CondTok {
    Not,
    And,
    Or,
    LParen,
    RParen,
    Comma,
    Ident(String),
    Str(String),
}

fn lex_cond(input: &str) -> Option<Vec<CondTok>> {
    let mut out = Vec::new();
    let mut rest = input.trim();
    while !rest.is_empty() {
        let ch = rest.chars().next()?;
        if ch.is_whitespace() {
            rest = rest.trim_start();
            continue;
        }
        match ch {
            '(' => {
                out.push(CondTok::LParen);
                rest = &rest[1..];
            }
            ')' => {
                out.push(CondTok::RParen);
                rest = &rest[1..];
            }
            ',' => {
                out.push(CondTok::Comma);
                rest = &rest[1..];
            }
            '!' => {
                out.push(CondTok::Not);
                rest = &rest[1..];
            }
            '&' if rest.starts_with("&&") => {
                out.push(CondTok::And);
                rest = &rest[2..];
            }
            '|' if rest.starts_with("||") => {
                out.push(CondTok::Or);
                rest = &rest[2..];
            }
            '"' => {
                let (s, tail) = parse_one_string(rest)?;
                out.push(CondTok::Str(s));
                rest = tail;
            }
            c if c.is_ascii_alphabetic() || c == '_' => {
                let end = rest
                    .find(|x: char| !(x.is_ascii_alphanumeric() || x == '_'))
                    .unwrap_or(rest.len());
                let word = &rest[..end];
                if word.eq_ignore_ascii_case("not") {
                    out.push(CondTok::Not);
                } else if word.eq_ignore_ascii_case("and") {
                    out.push(CondTok::And);
                } else if word.eq_ignore_ascii_case("or") {
                    out.push(CondTok::Or);
                } else {
                    out.push(CondTok::Ident(word.to_string()));
                }
                rest = &rest[end..];
            }
            _ => return None,
        }
    }
    Some(out)
}

fn parse_or(toks: &[CondTok], pos: &mut usize, facts: &Facts, depth: usize) -> Option<bool> {
    let mut v = parse_and(toks, pos, facts, depth)?;
    while matches!(toks.get(*pos), Some(CondTok::Or)) {
        *pos += 1;
        v |= parse_and(toks, pos, facts, depth)?;
    }
    Some(v)
}

fn parse_and(toks: &[CondTok], pos: &mut usize, facts: &Facts, depth: usize) -> Option<bool> {
    let mut v = parse_atom(toks, pos, facts, depth)?;
    while matches!(toks.get(*pos), Some(CondTok::And)) {
        *pos += 1;
        v &= parse_atom(toks, pos, facts, depth)?;
    }
    Some(v)
}

fn parse_atom(toks: &[CondTok], pos: &mut usize, facts: &Facts, depth: usize) -> Option<bool> {
    if depth > MAX_DEPTH {
        return None;
    }
    match toks.get(*pos)? {
        CondTok::Not => {
            *pos += 1;
            Some(!parse_atom(toks, pos, facts, depth + 1)?)
        }
        CondTok::LParen => {
            *pos += 1;
            let v = parse_or(toks, pos, facts, depth + 1)?;
            if !matches!(toks.get(*pos), Some(CondTok::RParen)) {
                return None;
            }
            *pos += 1;
            Some(v)
        }
        CondTok::Ident(name) => {
            *pos += 1;
            if name.eq_ignore_ascii_case("true") {
                return Some(true);
            }
            if name.eq_ignore_ascii_case("false") {
                return Some(false);
            }
            if name.eq_ignore_ascii_case("DataFileExists") {
                if !matches!(toks.get(*pos), Some(CondTok::LParen)) {
                    return None;
                }
                *pos += 1;
                let mut found_all = true;
                loop {
                    let CondTok::Str(file) = toks.get(*pos)? else {
                        return None;
                    };
                    *pos += 1;
                    let norm = file.replace('\\', "/").to_ascii_lowercase();
                    let exists = !file_state(file, "missing", facts) || facts.paths.contains(&norm);
                    found_all &= exists;
                    if matches!(toks.get(*pos), Some(CondTok::Comma)) {
                        *pos += 1;
                        continue;
                    }
                    break;
                }
                if !matches!(toks.get(*pos), Some(CondTok::RParen)) {
                    return None;
                }
                *pos += 1;
                return Some(found_all);
            }
            None
        }
        _ => None,
    }
}

struct WizardEval<'a> {
    lines: Vec<String>,
    idx: usize,
    root: &'a Path,
    pkgs: &'a [SubPackage],
    facts: &'a Facts,
    selected: HashSet<String>,
    steps: Vec<Step>,
    notes: Vec<String>,
    total_items: usize,
    cancelled: Option<String>,
    returned: bool,
}

impl<'a> WizardEval<'a> {
    fn run(&mut self, enabled: bool, interactive: bool, depth: usize, target_pkgs: Option<&mut HashSet<String>>) -> bool {
        if depth > MAX_DEPTH {
            return false;
        }
        let mut target_pkgs = target_pkgs;
        while self.idx < self.lines.len() && !self.returned && self.cancelled.is_none() {
            let line = self.lines[self.idx].clone();
            let (kw, rest) = split_keyword(&line);
            if kw.eq_ignore_ascii_case("Elif")
                || kw.eq_ignore_ascii_case("Else")
                || kw.eq_ignore_ascii_case("EndIf")
                || kw.eq_ignore_ascii_case("Case")
                || kw.eq_ignore_ascii_case("Default")
                || kw.eq_ignore_ascii_case("Break")
                || kw.eq_ignore_ascii_case("EndSelect")
            {
                return true;
            }
            self.idx += 1;

            if kw.eq_ignore_ascii_case("Return") {
                if target_pkgs.is_some() {
                    return false;
                }
                if enabled {
                    self.returned = true;
                }
                continue;
            }
            if kw.eq_ignore_ascii_case("Cancel") {
                if target_pkgs.is_some() {
                    return false;
                }
                let reason = if rest.is_empty() {
                    String::new()
                } else {
                    match parse_string_args(rest) {
                        Some(mut args) if args.len() == 1 => args.pop().unwrap_or_default(),
                        _ => return false,
                    }
                };
                if enabled {
                    self.cancelled = Some(reason);
                }
                continue;
            }
            if kw.eq_ignore_ascii_case("Note") {
                let Some(args) = parse_string_args(rest) else {
                    return false;
                };
                if args.len() != 1 {
                    return false;
                }
                if enabled {
                    self.notes.push(args[0].clone());
                }
                continue;
            }
            if kw.eq_ignore_ascii_case("SelectSubPackage") {
                let Some(args) = parse_string_args(rest) else {
                    return false;
                };
                if args.len() != 1 {
                    return false;
                }
                if enabled {
                    let Some(pkg) = find_subpackage(self.pkgs, &args[0]) else {
                        return false;
                    };
                    if let Some(ref mut set) = target_pkgs {
                        set.insert(pkg.name.clone());
                    } else {
                        self.selected.insert(pkg.name.clone());
                    }
                }
                continue;
            }
            if kw.eq_ignore_ascii_case("DeSelectSubPackage") {
                let Some(args) = parse_string_args(rest) else {
                    return false;
                };
                if args.len() != 1 {
                    return false;
                }
                if enabled {
                    let Some(pkg) = find_subpackage(self.pkgs, &args[0]) else {
                        return false;
                    };
                    if !self.steps.is_empty() {
                        return false;
                    }
                    if let Some(ref mut set) = target_pkgs {
                        if self.selected.contains(&pkg.name) || !set.remove(&pkg.name) {
                            return false;
                        }
                    } else {
                        self.selected.remove(&pkg.name);
                    }
                }
                continue;
            }
            if kw.eq_ignore_ascii_case("SelectAll") {
                if !rest.is_empty() {
                    return false;
                }
                if enabled {
                    for pkg in self.pkgs {
                        if let Some(ref mut set) = target_pkgs {
                            set.insert(pkg.name.clone());
                        } else {
                            self.selected.insert(pkg.name.clone());
                        }
                    }
                }
                continue;
            }
            if kw.eq_ignore_ascii_case("DeSelectAll") {
                if !rest.is_empty() {
                    return false;
                }
                if enabled {
                    if !self.steps.is_empty() {
                        return false;
                    }
                    if let Some(ref mut set) = target_pkgs {
                        if !self.selected.is_empty() {
                            return false;
                        }
                        set.clear();
                    } else {
                        self.selected.clear();
                    }
                }
                continue;
            }
            if kw.eq_ignore_ascii_case("If") {
                let Some(cond) = eval_condition(rest, self.facts) else {
                    return false;
                };
                let mut branch_taken = enabled && cond;
                let mut seen_else = false;
                if !self.run(branch_taken, interactive, depth + 1, target_pkgs.as_deref_mut()) {
                    return false;
                }
                if self.returned || self.cancelled.is_some() {
                    return true;
                }
                loop {
                    let Some(next) = self.lines.get(self.idx).cloned() else {
                        return false;
                    };
                    let (nkw, nrest) = split_keyword(&next);
                    self.idx += 1;
                    if nkw.eq_ignore_ascii_case("Elif") {
                        if seen_else {
                            return false;
                        }
                        let Some(c) = eval_condition(nrest, self.facts) else {
                            return false;
                        };
                        let run_this = enabled && !branch_taken && c;
                        if run_this {
                            branch_taken = true;
                        }
                        if !self.run(run_this, interactive, depth + 1, target_pkgs.as_deref_mut()) {
                            return false;
                        }
                        if self.returned || self.cancelled.is_some() {
                            return true;
                        }
                    } else if nkw.eq_ignore_ascii_case("Else") {
                        if seen_else || !nrest.is_empty() {
                            return false;
                        }
                        seen_else = true;
                        let run_this = enabled && !branch_taken;
                        branch_taken = true;
                        if !self.run(run_this, interactive, depth + 1, target_pkgs.as_deref_mut()) {
                            return false;
                        }
                        if self.returned || self.cancelled.is_some() {
                            return true;
                        }
                    } else if nkw.eq_ignore_ascii_case("EndIf") {
                        break;
                    } else {
                        return false;
                    }
                }
                continue;
            }
            if (kw.eq_ignore_ascii_case("SelectOne") || kw.eq_ignore_ascii_case("SelectMany")) && interactive {
                let many = kw.eq_ignore_ascii_case("SelectMany");
                let Some(args) = parse_string_args(rest) else {
                    return false;
                };
                if args.len() < 4 || (args.len() - 1) % 3 != 0 {
                    return false;
                }
                let option_count = (args.len() - 1) / 3;
                if option_count > MAX_OPTIONS_PER_STEP {
                    return false;
                }
                let prompt_title = args[0].clone();
                let mut plugins: Vec<Plug> = Vec::with_capacity(option_count);
                for [raw_label, desc, img_rel] in args[1..].as_chunks::<3>().0 {
                    let (label, is_default) = match raw_label.strip_prefix('|') {
                        Some(stripped) => (stripped.to_string(), true),
                        None => (raw_label.clone(), false),
                    };
                    let image = if img_rel.trim().is_empty() {
                        None
                    } else {
                        safe_root_file(self.root, img_rel)
                    };
                    plugins.push(Plug {
                        name: label,
                        description: desc.clone(),
                        image,
                        files: Vec::new(),
                        flags: Vec::new(),
                        typed: TypeSpec::Fixed(if is_default { Kind::Recommended } else { Kind::Optional }),
                    });
                }

                // Parse Case / Default / Break ... EndSelect
                let mut seen_cases = HashSet::new();
                let mut default_pkgs_deferred: Option<HashSet<String>> = None;
                loop {
                    let Some(next) = self.lines.get(self.idx).cloned() else {
                        return false;
                    };
                    let (ckw, crest) = split_keyword(&next);
                    self.idx += 1;
                    if ckw.eq_ignore_ascii_case("EndSelect") {
                        break;
                    }
                    if ckw.eq_ignore_ascii_case("Case") {
                        let Some(cargs) = parse_string_args(crest) else {
                            return false;
                        };
                        if cargs.len() != 1 {
                            return false;
                        }
                        let cname = cargs[0].strip_prefix('|').unwrap_or(&cargs[0]);
                        let Some(pidx) = plugins.iter().position(|p| p.name.eq_ignore_ascii_case(cname)) else {
                            return false;
                        };
                        if !seen_cases.insert(pidx) {
                            return false;
                        }
                        let mut case_pkgs = HashSet::new();
                        if !self.run(enabled, false, depth + 1, Some(&mut case_pkgs)) {
                            return false;
                        }
                        // Require explicit Break so fall-through cases fall back safely.
                        let Some(after) = self.lines.get(self.idx) else {
                            return false;
                        };
                        let (bkw, _) = split_keyword(after);
                        if !bkw.eq_ignore_ascii_case("Break") {
                            return false;
                        }
                        self.idx += 1;
                        if enabled {
                            for pkg in self.pkgs {
                                if case_pkgs.contains(&pkg.name) {
                                    self.total_items += 1;
                                    if self.total_items > MAX_TOTAL_ITEMS {
                                        return false;
                                    }
                                    let ord = plugins[pidx].files.len();
                                    plugins[pidx].files.push(subpackage_item(pkg, ord));
                                }
                            }
                        }
                    } else if ckw.eq_ignore_ascii_case("Default") {
                        if default_pkgs_deferred.is_some() || many {
                            return false;
                        }
                        let mut default_pkgs = HashSet::new();
                        if !self.run(enabled, false, depth + 1, Some(&mut default_pkgs)) {
                            return false;
                        }
                        if let Some(after) = self.lines.get(self.idx) {
                            let (bkw, _) = split_keyword(after);
                            if bkw.eq_ignore_ascii_case("Break") {
                                self.idx += 1;
                            }
                        }
                        default_pkgs_deferred = Some(default_pkgs);
                    } else {
                        return false;
                    }
                }
                if enabled {
                    if let Some(default_pkgs) = default_pkgs_deferred {
                        for (pidx, plug) in plugins.iter_mut().enumerate() {
                            if !seen_cases.contains(&pidx) {
                                for pkg in self.pkgs {
                                    if default_pkgs.contains(&pkg.name) {
                                        self.total_items += 1;
                                        if self.total_items > MAX_TOTAL_ITEMS {
                                            return false;
                                        }
                                        let ord = plug.files.len();
                                        plug.files.push(subpackage_item(pkg, ord));
                                    }
                                }
                            }
                        }
                    }
                }
                if enabled {
                    if self.steps.len() >= MAX_STEPS {
                        return false;
                    }
                    self.steps.push(Step {
                        name: prompt_title.clone(),
                        visible: None,
                        groups: vec![Group {
                            name: prompt_title,
                            kind: if many { GroupKind::Any } else { GroupKind::ExactlyOne },
                            plugins,
                        }],
                    });
                }
                continue;
            }
            // Any other directive (For, While, EditINI, Exec, variables, etc.) is unsupported.
            return false;
        }
        true
    }
}

fn eval_wizard_txt(source: &str, root: &Path, pkgs: &[SubPackage], facts: &Facts) -> WizardOutcome {
    let lines = preprocess_lines(source);
    let mut ev = WizardEval {
        lines,
        idx: 0,
        root,
        pkgs,
        facts,
        selected: HashSet::new(),
        steps: Vec::new(),
        notes: Vec::new(),
        total_items: 0,
        cancelled: None,
        returned: false,
    };
    if !ev.run(true, true, 0, None) {
        return WizardOutcome::Unsupported;
    }
    if let Some(reason) = ev.cancelled {
        return WizardOutcome::Cancel(reason);
    }
    if ev.idx < ev.lines.len() && !ev.returned {
        return WizardOutcome::Unsupported;
    }
    let required: Vec<Item> = pkgs
        .iter()
        .filter(|p| ev.selected.contains(&p.name))
        .enumerate()
        .map(|(ord, p)| subpackage_item(p, ord))
        .collect();
    WizardOutcome::Resolved {
        required,
        steps: ev.steps,
        notes: ev.notes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_facts() -> FactsInput {
        FactsInput {
            active: HashSet::new(),
            present: HashSet::new(),
            paths: HashSet::new(),
        }
    }

    fn make_bain_fixture(tag: &str, files: &[(&str, &[u8])]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("nvf-bain-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for (rel, bytes) in files {
            let full = root.join(rel);
            if let Some(p) = full.parent() {
                std::fs::create_dir_all(p).unwrap();
            }
            std::fs::write(&full, bytes).unwrap();
        }
        root
    }

    #[test]
    fn numbered_bain_subpackages_present_checklist_with_00_preselected_and_numeric_priority() {
        let root = make_bain_fixture(
            "checklist",
            &[
                ("00 Core/core.esp", b"TES4"),
                ("01 Textures/textures/a.dds", b"dds"),
                ("10 Patch/textures/a.dds", b"dds2"),
            ],
        );
        let Staged::Wizard(mut w) = stage(&root, no_facts()).unwrap() else {
            panic!("expected BAIN wizard checklist");
        };
        assert!(w.note.contains("BAIN"));
        // Default selection has 00 Core checked and 01/10 unchecked.
        let plan_default = w.take_plan().unwrap();
        assert_eq!(plan_default.items.len(), 1);
        assert_eq!(plan_default.items[0].source, "00 Core");

        // Selecting all three keeps ascending numeric priority: 00 < 01 < 10.
        w.apply_choices("0 0 0\n0 0 1\n0 0 2");
        let plan_all = w.take_plan().unwrap();
        assert_eq!(plan_all.items.len(), 3);
        assert_eq!(plan_all.items[0].source, "00 Core");
        assert_eq!(plan_all.items[1].source, "01 Textures");
        assert_eq!(plan_all.items[2].source, "10 Patch");
        assert!(plan_all.items[0].priority < plan_all.items[1].priority);
        assert!(plan_all.items[1].priority < plan_all.items[2].priority);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wizard_txt_select_one_and_data_file_exists_synthesize_wizard_and_plan() {
        let script = r#"
; BAIN wizard.txt test
SelectSubPackage "00 Core"
If DataFileExists("DeadMoney.esm")
    SelectSubPackage "02 DeadMoney Patch"
EndIf
SelectOne "Choose texture size", \
    "|1K", "Balanced textures", "", \
    "2K", "High-res textures", ""
    Case "1K"
        SelectSubPackage "01 Textures 1K"
        Break
    Case "2K"
        SelectSubPackage "01 Textures 2K"
        Break
EndSelect
"#;
        let root = make_bain_fixture(
            "wizard-interactive",
            &[
                ("wizard.txt", script.as_bytes()),
                ("00 Core/core.esp", b"TES4"),
                ("01 Textures 1K/textures/x.dds", b"1k"),
                ("01 Textures 2K/textures/x.dds", b"2k"),
                ("02 DeadMoney Patch/dm.esp", b"TES4"),
            ],
        );
        let mut facts = no_facts();
        facts.active.insert("DeadMoney.esm".into());
        let Staged::Wizard(mut w) = stage(&root, facts).unwrap() else {
            panic!("expected interactive BAIN wizard");
        };
        // Default option is |1K, plus required 00 Core and 02 DeadMoney Patch.
        let plan_1k = w.take_plan().unwrap();
        let sources_1k: Vec<&str> = plan_1k.items.iter().map(|i| i.source.as_str()).collect();
        assert!(sources_1k.contains(&"00 Core"));
        assert!(sources_1k.contains(&"01 Textures 1K"));
        assert!(sources_1k.contains(&"02 DeadMoney Patch"));
        assert!(!sources_1k.contains(&"01 Textures 2K"));

        // Switch choice to 2K.
        w.apply_choices("0 0 1");
        let plan_2k = w.take_plan().unwrap();
        let sources_2k: Vec<&str> = plan_2k.items.iter().map(|i| i.source.as_str()).collect();
        assert!(sources_2k.contains(&"01 Textures 2K"));
        assert!(!sources_2k.contains(&"01 Textures 1K"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wizard_txt_unconditional_resolves_directly_to_plan() {
        let script = r#"
SelectSubPackage "00 Core"
SelectSubPackage "01 Patch"
"#;
        let root = make_bain_fixture(
            "wizard-plan",
            &[
                ("wizard.txt", script.as_bytes()),
                ("00 Core/core.esp", b"TES4"),
                ("01 Patch/patch.esp", b"TES4"),
            ],
        );
        let Staged::Plan(plan) = stage(&root, no_facts()).unwrap() else {
            panic!("expected direct Plan when wizard.txt has no interactive prompts");
        };
        assert_eq!(plan.items.len(), 2);
        assert_eq!(plan.items[0].source, "00 Core");
        assert_eq!(plan.items[1].source, "01 Patch");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wizard_txt_unsupported_directive_falls_back_to_bain_checklist() {
        let script = r#"
SelectSubPackage "00 Core"
EditINI("Fallout.ini", "General", "bTest", 1)
"#;
        let root = make_bain_fixture(
            "wizard-fallback",
            &[
                ("wizard.txt", script.as_bytes()),
                ("00 Core/core.esp", b"TES4"),
                ("01 Extra/extra.esp", b"TES4"),
            ],
        );
        let Staged::Wizard(w) = stage(&root, no_facts()).unwrap() else {
            panic!("expected fallback BAIN checklist wizard");
        };
        assert!(w.note.contains("unsupported"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wizard_txt_oversized_and_symlinked_are_rejected() {
        let big = ";".repeat(WIZARD_LIMIT as usize + 1);
        let root = make_bain_fixture(
            "wizard-limits",
            &[
                ("wizard.txt", big.as_bytes()),
                ("00 Core/core.esp", b"TES4"),
            ],
        );
        assert!(stage(&root, no_facts()).is_err());

        #[cfg(unix)]
        {
            std::fs::remove_file(root.join("wizard.txt")).unwrap();
            std::os::unix::fs::symlink(root.join("00 Core/core.esp"), root.join("wizard.txt")).unwrap();
            assert!(stage(&root, no_facts()).is_err());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wizard_txt_edge_cases_fallback_and_disk_overwrite_order() {
        // 1. Malformed Else followed by Elif -> fallback
        let bad_if = "If False\nSelectSubPackage \"00 Core\"\nElse\nSelectSubPackage \"00 Core\"\nElif True\nSelectSubPackage \"01 Patch\"\nEndIf\n";
        let root = make_bain_fixture(
            "edge-cases",
            &[
                ("wizard.txt", bad_if.as_bytes()),
                ("00 Core/Data/textures/a.dds", b"low"),
                ("01 Patch/Data/textures/a.dds", b"high"),
            ],
        );
        let Staged::Wizard(w) = stage(&root, no_facts()).unwrap() else {
            panic!("expected fallback on malformed Else/Elif");
        };
        assert!(w.note.contains("unsupported"));

        // 2. RequireVersions -> fallback (never silently passes unverified versions)
        std::fs::write(root.join("wizard.txt"), "RequireVersions \"1.4.0.525\"\nSelectSubPackage \"00 Core\"\n").unwrap();
        let Staged::Wizard(w2) = stage(&root, no_facts()).unwrap() else {
            panic!("expected fallback on RequireVersions");
        };
        assert!(w2.note.contains("unsupported"));

        // 3. Cancel inside Case -> fallback instead of cancelling during parse
        let case_cancel = "SelectOne \"Pick\", \"|Keep\", \"\", \"\", \"Abort\", \"\", \"\"\nCase \"Keep\"\nSelectSubPackage \"00 Core\"\nBreak\nCase \"Abort\"\nCancel \"nope\"\nBreak\nEndSelect\n";
        std::fs::write(root.join("wizard.txt"), case_cancel).unwrap();
        let Staged::Wizard(w3) = stage(&root, no_facts()).unwrap() else {
            panic!("expected fallback on Case Cancel");
        };
        assert!(w3.note.contains("unsupported"));

        // 4. Data/ subfolder hoisting + on-disk overwrite priority (01 Patch overwrites 00 Core)
        std::fs::write(root.join("wizard.txt"), "SelectSubPackage \"00 Core\"\nSelectSubPackage \"01 Patch\"\n").unwrap();
        let Staged::Plan(plan) = stage(&root, no_facts()).unwrap() else {
            panic!("expected Plan");
        };
        assert_eq!(plan.items[0].source, "00 Core/Data");
        assert_eq!(plan.items[1].source, "01 Patch/Data");
        let mods_dir = root.join("_mods_out");
        std::fs::create_dir_all(&mods_dir).unwrap();
        let installed_name = place_plan(&mods_dir, &plan).unwrap();
        assert_eq!(std::fs::read(mods_dir.join(&installed_name).join("textures/a.dds")).unwrap(), b"high");

        // 5. Intermediate symlink on image path is rejected
        #[cfg(unix)]
        {
            let ext_dir = std::env::temp_dir().join(format!("nvf-bain-ext-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&ext_dir);
            std::fs::create_dir_all(&ext_dir).unwrap();
            std::fs::write(ext_dir.join("pic.png"), b"notpng").unwrap();
            std::os::unix::fs::symlink(&ext_dir, root.join("images")).unwrap();
            assert!(safe_root_file(&root, "images/pic.png").is_none());
            let _ = std::fs::remove_dir_all(&ext_dir);
        }

        // 6. Loose plugin at archive root alongside numbered dirs is NOT treated as pure BAIN
        std::fs::write(root.join("root.esp"), b"TES4").unwrap();
        assert!(bain::try_stage(&root, None, "edge", &Facts::from_input(no_facts())).unwrap().is_none());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn bain_rejects_more_than_256_subpackages() {
        let root = std::env::temp_dir().join(format!("nvf-bain-257-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for i in 0..=MAX_SUBPACKAGES {
            let dir = root.join(format!("{i:03} Pkg"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("p.esp"), b"TES4").unwrap();
        }
        assert!(detect_subpackages(&root).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn bain_round2_regressions_two_step_deselect_default_first_and_doc_dirs() {
        // 1. Numbered doc-only directories do not trigger BAIN.
        let docs_root = make_bain_fixture(
            "docs-only",
            &[("00 Docs/readme.txt", b"hi"), ("01 Notes/changelog.txt", b"log")],
        );
        assert!(bain::try_stage(&docs_root, None, "docs", &Facts::from_input(no_facts())).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&docs_root);

        // 2. Default before Case does not attach Default files to the later Case.
        let def_first = "SelectOne \"Pick\", \"|A\", \"\", \"\", \"B\", \"\", \"\"\nDefault\nSelectSubPackage \"01 Patch\"\nBreak\nCase \"A\"\nSelectSubPackage \"00 Core\"\nBreak\nEndSelect\n";
        let root = make_bain_fixture(
            "round2",
            &[
                ("wizard.txt", def_first.as_bytes()),
                ("00 Core/core.esp", b"TES4"),
                ("01 Patch/patch.esp", b"TES4"),
            ],
        );
        let Staged::Wizard(mut w) = stage(&root, no_facts()).unwrap() else {
            panic!("expected wizard");
        };
        let plan_a = w.take_plan().unwrap();
        assert_eq!(plan_a.items.len(), 1);
        assert_eq!(plan_a.items[0].source, "00 Core");
        w.apply_choices("0 0 1");
        let plan_b = w.take_plan().unwrap();
        assert_eq!(plan_b.items.len(), 1);
        assert_eq!(plan_b.items[0].source, "01 Patch");

        // 3. Step 2 DeSelectAll / DeSelectSubPackage after Step 1 -> fallback to checklist.
        for second in ["DeSelectAll", "SelectSubPackage \"00 Core\"\nDeSelectSubPackage \"00 Core\""] {
            let two_step = format!(
                "SelectOne \"S1\", \"|A\", \"\", \"\"\nCase \"A\"\nSelectSubPackage \"00 Core\"\nBreak\nEndSelect\nSelectOne \"S2\", \"|Clear\", \"\", \"\"\nCase \"Clear\"\n{second}\nBreak\nEndSelect\n"
            );
            std::fs::write(root.join("wizard.txt"), two_step).unwrap();
            let Staged::Wizard(wf) = stage(&root, no_facts()).unwrap() else {
                panic!("expected fallback on cross-step deselect");
            };
            assert!(wf.note.contains("unsupported"));
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
