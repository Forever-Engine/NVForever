//! Allowlisted installer grammar. Consume the entire script or discard all partial output.
use super::*;
use std::io::Read;

const LIMIT: u64 = 512 * 1024;

pub(super) fn linked(path: &Path) -> bool {
    let Ok(meta) = path.symlink_metadata() else { return true };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    meta.is_symlink()
}

pub(super) fn find(dir: &Path) -> Result<Option<PathBuf>, String> {
    for root in std::iter::once(dir.to_owned()).chain(subdirs(dir)) {
        let Some(folder) = ci_child(&root, "fomod") else { continue };
        if linked(&folder) || linked(&root) {
            return Err("The installer folder is a link.".into());
        }
        if let Some(path) = ci_child(&folder, "script.cs") {
            if linked(&path) || !path.is_file() {
                return Err("Expected a regular fomod/script.cs file.".into());
            }
            return Ok(Some(path));
        }
    }
    Ok(None)
}

pub(super) fn stage_script(path: &Path, temp: Option<PathBuf>, title: &str, facts: Facts) -> Result<Staged, String> {
    let root = path.parent().and_then(Path::parent).ok_or("Missing installer root")?.to_owned();
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("fomod/script.cs: {e}"))?;
    if bytes.len() > LIMIT as usize {
        return Err("fomod/script.cs exceeds 512 KiB.".into());
    }
    let name = default_install_name(title).unwrap_or_else(|| "mod".into());
    let mut steps = Vec::new();
    let mut required = Vec::new();
    let tokens = std::str::from_utf8(&bytes).ok().and_then(lex);
    let mut parser = Parser {
        tokens: tokens.as_deref().unwrap_or_default(),
        root: &root,
        facts: &facts,
        steps: &mut steps,
        priority: 0,
        unsafe_path: false,
    };
    let parsed = parser.program(&mut required);
    if parser.unsafe_path {
        return Err("Unsafe path in fomod/script.cs.".into());
    }
    if parsed.is_none() || parser.priority == 0 {
        let tree = scan_manual(&root);
        let note = "The launcher couldn’t statically translate fomod/script.cs. Choose the files to install manually.".into();
        return Ok(Staged::ManualFallback {
            name,
            root,
            tree,
            temp,
            note,
        });
    }
    if steps.is_empty() {
        return Ok(Staged::Plan(Plan {
            name,
            root,
            items: required,
            temp,
        }));
    }
    let rows = steps.iter().map(|s| vec![vec![false; s.groups[0].plugins.len()]]).collect();
    let mut wizard = Wizard {
        title: title.into(),
        folder_name: name,
        note: "Statically translated from fomod/script.cs.".into(),
        error: None,
        root,
        temp,
        steps,
        required,
        patterns: vec![],
        chosen: choices::Choices::new(rows),
        at: 0,
        facts,
        image: None,
    };
    wizard.normalize();
    Ok(Staged::Wizard(wizard))
}

// String tokens keep their opening quote as a tag, so text cannot become syntax.
fn lex(source: &str) -> Option<Vec<String>> {
    let mut chars = source.trim_start_matches('\u{feff}').chars().peekable();
    let mut tokens = Vec::new();
    while let Some(c) = chars.next() {
        let mut token = c.to_string();
        match c {
            c if c.is_whitespace() => continue,
            '/' if chars.next_if_eq(&'/').is_some() => {
                chars.find(|c| matches!(c, '\r' | '\n'));
                continue;
            }
            '/' if chars.next_if_eq(&'*').is_some() => {
                loop {
                    if chars.next()? == '*' && chars.next_if_eq(&'/').is_some() {
                        break;
                    }
                }
                continue;
            }
            '"' | '@' => {
                let verbatim = c == '@';
                if verbatim && chars.next()? != '"' {
                    return None;
                }
                token = "\"".into();
                loop {
                    let ch = chars.next()?;
                    if ch == '"' {
                        if verbatim && chars.next_if_eq(&'"').is_some() {
                            token.push('"');
                            continue;
                        }
                        break;
                    }
                    token.push(if !verbatim && ch == '\\' {
                        match chars.next()? {
                            '\\' => '\\',
                            '"' => '"',
                            'n' => '\n',
                            'r' => '\r',
                            't' => '\t',
                            _ => return None,
                        }
                    } else {
                        ch
                    });
                }
            }
            c if c.is_ascii_alphanumeric() || c == '_' => {
                while let Some(ch) = chars.next_if(|v| v.is_ascii_alphanumeric() || *v == '_') {
                    token.push(ch);
                }
            }
            '=' | '!' if chars.next_if_eq(&'=').is_some() => token.push('='),
            '&' | '|' if chars.next_if_eq(&c).is_some() => token.push(c),
            '(' | ')' | '{' | '}' | '[' | ']' | ';' | ',' | '.' | ':' | '!' | '=' => (),
            _ => return None,
        }
        tokens.push(token);
    }
    Some(tokens)
}

struct Parser<'a> {
    tokens: &'a [String],
    root: &'a Path,
    facts: &'a Facts,
    steps: &'a mut Vec<Step>,
    priority: i32,
    unsafe_path: bool,
}

impl<'a> Parser<'a> {
    fn take(&mut self) -> Option<&'a str> {
        let (first, rest) = self.tokens.split_first()?;
        self.tokens = rest;
        Some(first)
    }

    fn eat(&mut self, word: &str) -> bool {
        if self.tokens.first().is_some_and(|t| t == word) {
            self.tokens = &self.tokens[1..];
            true
        } else {
            false
        }
    }

    fn expect(&mut self, word: &str) -> Option<()> {
        self.eat(word).then_some(())
    }

    fn literal(&mut self) -> Option<&'a str> {
        self.take()?.strip_prefix('"')
    }

    fn identifier(&mut self) -> Option<&'a str> {
        let word = self.take()?;
        word.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_').then_some(word)
    }

    fn program(&mut self, files: &mut Vec<Item>) -> Option<()> {
        while self.eat("using") {
            self.identifier()?;
            while self.eat(".") {
                self.identifier()?;
            }
            self.expect(";")?;
        }
        let namespace = self.eat("namespace");
        if namespace {
            self.identifier()?;
            self.expect("{")?;
        }
        let class = self.eat("public") || self.tokens.first()?.as_str() == "class";
        if class {
            self.expect("class")?;
            self.identifier()?;
            if self.eat(":") {
                self.expect("BaseScript")?;
            }
            self.expect("{")?;
            self.eat("public");
            self.eat("static");
            self.eat("override");
            let boolean = match self.take()? {
                "bool" => true,
                "void" => false,
                _ => return None,
            };
            if !matches!(self.take()?, "OnActivate" | "Install" | "Main") {
                return None;
            }
            self.expect("(")?;
            self.expect(")")?;
            self.expect("{")?;
            while !self.eat("}") {
                if boolean && self.eat("return") {
                    self.expect("true")?;
                    self.expect(";")?;
                    self.expect("}")?;
                    break;
                }
                self.statement(files, true, true, 0)?;
            }
            self.expect("}")?;
        } else {
            while !self.tokens.is_empty() && !(namespace && self.tokens[0] == "}") {
                self.statement(files, true, true, 0)?;
            }
        }
        if namespace {
            self.expect("}")?;
        }
        self.tokens.is_empty().then_some(())
    }

    fn statement(&mut self, files: &mut Vec<Item>, enabled: bool, interactive: bool, depth: usize) -> Option<()> {
        if depth > 24 {
            return None;
        }
        if self.eat("{") {
            while !self.eat("}") {
                self.statement(files, enabled, interactive, depth + 1)?;
            }
        } else if self.eat("if") {
            self.expect("(")?;
            if interactive && self.eat("MessageBox") {
                self.prompt(enabled, depth + 1)?;
            } else {
                let condition = self.condition(0)?;
                self.expect(")")?;
                self.statement(files, enabled && condition, interactive, depth + 1)?;
                if self.eat("else") {
                    self.statement(files, enabled && !condition, interactive, depth + 1)?;
                }
            }
        } else if interactive && matches!(self.tokens.first()?.as_str(), "var" | "int" | "string" | "switch" | "Select") {
            self.select(enabled, depth + 1)?;
        } else {
            self.install(files, enabled)?;
        }
        Some(())
    }

    fn install(&mut self, files: &mut Vec<Item>, enabled: bool) -> Option<()> {
        let copy = match self.take()? {
            "InstallFileFromFomod" => false,
            "CopyDataFile" => true,
            _ => return None,
        };
        self.expect("(")?;
        let source = self.literal()?;
        let dest = if self.eat(",") {
            self.literal()?
        } else if copy {
            return None;
        } else {
            source
        };
        self.expect(")")?;
        self.expect(";")?;
        let (Ok(rel), Ok(_)) = (rel_path(source), rel_path(dest)) else {
            self.unsafe_path = true;
            return None;
        };
        if rel.as_os_str().is_empty()
            || source.len() > ITEM_PATH_MAX
            || dest.len() > ITEM_PATH_MAX
            || source.contains('\0')
            || dest.contains('\0')
        {
            return None;
        }
        if enabled {
            let mut path = self.root.to_owned();
            for component in rel.components() {
                path.push(component);
                if linked(&path) {
                    self.unsafe_path = path.symlink_metadata().is_ok();
                    return None;
                }
            }
            let folder = path.is_dir();
            if !folder && !path.is_file() {
                return None;
            }
            self.priority += 1;
            files.push(Item {
                source: source.into(),
                destination: dest.into(),
                priority: self.priority,
                folder,
                order: files.len(),
            });
        }
        Some(())
    }

    fn condition(&mut self, depth: usize) -> Option<bool> {
        let mut value = self.and(depth)?;
        while self.eat("||") {
            value |= self.and(depth)?;
        }
        Some(value)
    }

    fn and(&mut self, depth: usize) -> Option<bool> {
        let mut value = self.atom(depth)?;
        while self.eat("&&") {
            value &= self.atom(depth)?;
        }
        Some(value)
    }

    fn atom(&mut self, depth: usize) -> Option<bool> {
        if depth > 24 {
            return None;
        }
        if self.eat("!") {
            return Some(!self.atom(depth + 1)?);
        }
        if self.eat("(") {
            let value = self.condition(depth + 1)?;
            self.expect(")")?;
            return Some(value);
        }
        let call = self.take()?;
        self.expect("(")?;
        let file = self.literal()?;
        self.expect(")")?;
        let name = file.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
        match call {
            "DataFileExists" => {
                Some(!file_state(file, "missing", self.facts) || self.facts.paths.contains(&file.replace('\\', "/").to_ascii_lowercase()))
            }
            "PluginExists" => Some(self.facts.present.contains(&name) || self.facts.active.contains(&name)),
            "IsPluginActive" => Some(self.facts.active.contains(&name)),
            _ => None,
        }
    }
    fn prompt(&mut self, enabled: bool, depth: usize) -> Option<()> {
        self.expect(".")?;
        self.expect("Show")?;
        self.expect("(")?;
        let message = self.literal()?;
        self.expect(",")?;
        let title = self.literal()?;
        self.expect(",")?;
        self.expect("MessageBoxButtons")?;
        self.expect(".")?;
        self.expect("YesNo")?;
        self.expect(")")?;
        let equal = match self.take()? {
            "==" => true,
            "!=" => false,
            _ => return None,
        };
        self.expect("DialogResult")?;
        self.expect(".")?;
        let yes = match self.take()? {
            "Yes" => equal,
            "No" => !equal,
            _ => return None,
        };
        self.expect(")")?;
        let mut plugins = vec![option("Yes"), option("No")];
        self.statement(&mut plugins[usize::from(!yes)].files, enabled, false, depth)?;
        if self.eat("else") {
            self.statement(&mut plugins[usize::from(yes)].files, enabled, false, depth)?;
        }
        if enabled {
            self.step(title, message, GroupKind::ExactlyOne, plugins)?;
        }
        Some(())
    }

    fn labels(&mut self) -> Option<Vec<Plug>> {
        if self.eat("new") {
            self.eat("string");
            self.expect("[")?;
            self.expect("]")?;
        }
        self.expect("{")?;
        let mut options = Vec::new();
        while !self.eat("}") {
            let label = self.literal()?;
            if label.trim().is_empty() || options.len() >= 256 || options.iter().any(|p: &Plug| p.name == label) {
                return None;
            }
            options.push(option(label));
            if !self.eat(",") {
                self.expect("}")?;
                break;
            }
        }
        (!options.is_empty()).then_some(options)
    }

    fn binding(&mut self) -> Option<&'a str> {
        if !matches!(self.take()?, "int" | "string" | "var") {
            return None;
        }
        if self.eat("[") {
            self.expect("]")?;
        }
        let name = self.identifier()?;
        self.expect("=")?;
        Some(name)
    }

    // Only immediate consumers of Select are supported. Never infer the value
    // of an arbitrary variable or let choices leak into later statements.
    fn select(&mut self, enabled: bool, depth: usize) -> Option<()> {
        let mut array = None;
        if matches!(self.tokens.first()?.as_str(), "var" | "string" | "int") {
            let before = self.tokens;
            let name = self.binding()?;
            if self.tokens.first()? == "Select" {
                self.tokens = before;
            } else {
                array = Some((name, self.labels()?));
                self.expect(";")?;
            }
        }
        let direct = self.eat("switch");
        let variable = if direct {
            self.expect("(")?;
            None
        } else if self.tokens.first()? == "Select" {
            None
        } else {
            Some(self.binding()?)
        };
        self.expect("Select")?;
        self.expect("(")?;
        let mut plugins = if let Some((name, options)) = array {
            self.expect(name)?;
            options
        } else {
            self.labels()?
        };
        self.expect(",")?;
        let title = self.literal()?;
        self.expect(",")?;
        let many = match self.take()? {
            "true" => true,
            "false" => false,
            _ => return None,
        };
        self.expect(")")?;
        if variable.is_some() {
            self.expect(";")?;
        }
        let mut seen = HashSet::new();
        if direct || variable.is_none() || self.eat("switch") {
            if !direct && variable.is_some() {
                self.expect("(")?;
                self.expect(variable?)?;
                if !many && self.eat("[") {
                    self.expect("0")?;
                    self.expect("]")?;
                }
            }
            if direct || variable.is_some() {
                self.expect(")")?;
            }
            self.expect("{")?;
            while !self.eat("}") {
                self.expect("case")?;
                let index = self.index(&plugins)?;
                if !seen.insert(index) {
                    return None;
                }
                self.expect(":")?;
                while !self.eat("break") {
                    self.statement(&mut plugins[index].files, enabled, false, depth)?;
                }
                self.expect(";")?;
            }
        } else {
            let name = variable?;
            loop {
                self.expect("if")?;
                self.expect("(")?;
                self.expect(name)?;
                let index = if self.eat(".") {
                    self.expect("Contains")?;
                    self.expect("(")?;
                    let index = self.index(&plugins)?;
                    self.expect(")")?;
                    index
                } else {
                    if !many && self.eat("[") {
                        self.expect("0")?;
                        self.expect("]")?;
                    }
                    self.expect("==")?;
                    self.index(&plugins)?
                };
                if !seen.insert(index) {
                    return None;
                }
                self.expect(")")?;
                self.statement(&mut plugins[index].files, enabled, false, depth)?;
                if !many && self.eat("else") {
                    if self.tokens.first()? == "if" {
                        continue;
                    }
                    let mut remaining = (0..plugins.len()).filter(|i| !seen.contains(i));
                    let last = remaining.next()?;
                    if remaining.next().is_some() {
                        return None;
                    }
                    self.statement(&mut plugins[last].files, enabled, false, depth)?;
                    break;
                }
                if self.tokens.first().is_none_or(|t| t != "if") || self.tokens.get(2).is_none_or(|t| t != name) {
                    break;
                }
            }
        }
        if enabled {
            self.step(title, title, if many { GroupKind::Any } else { GroupKind::ExactlyOne }, plugins)?;
        }
        Some(())
    }

    fn index(&mut self, plugins: &[Plug]) -> Option<usize> {
        let token = self.take()?;
        if let Some(label) = token.strip_prefix('"') {
            plugins.iter().position(|p| p.name == label)
        } else {
            token.parse::<usize>().ok().filter(|&i| i < plugins.len())
        }
    }

    fn step(&mut self, title: &str, message: &str, kind: GroupKind, plugins: Vec<Plug>) -> Option<()> {
        if self.steps.len() >= 128 {
            return None;
        }
        if plugins.iter().any(|p| !p.files.is_empty()) {
            let group = Group {
                name: message.into(),
                kind,
                plugins,
            };
            self.steps.push(Step {
                name: title.into(),
                visible: None,
                groups: vec![group],
            });
        }
        Some(())
    }
}

fn option(name: &str) -> Plug {
    Plug {
        name: name.into(),
        description: String::new(),
        image: None,
        files: vec![],
        flags: vec![],
        typed: TypeSpec::Fixed(Kind::Optional),
    }
}
