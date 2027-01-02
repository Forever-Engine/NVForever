//! Words a code mod has shown in place of others (docs/codemods/api-0.4.md, "Shown words"):
//! a mod that turns one of the game's modes into its own can have the menus call it by the
//! mod's name, in the player's language, without touching a record, a setting or a script.
//!
//! The engine hands over the rules of the running mods ([`set`]); the fonts ask for a text
//! as it is to be drawn ([`shown`]). With no rules that is one look at a flag. What a player
//! types is drawn as typed ([`as_typed`]).

use std::borrow::Cow;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::RwLock;

/// One replacement: `from` shows as `to`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// The language of NVForever's own words it is for (`de`), or `*` for every one.
    pub language: String,
    pub from: String,
    pub to: String,
}

/// The language of a rule for every language.
pub const ANY: &str = "*";

/// The most rules one text may give, and the most characters of either side of one.
pub const MAX_RULES: usize = 128;
pub const MAX_WORDS: usize = 80;

/// The rules of `text`, one a line as `language|from|to`; Err says what is wrong. An empty
/// text has none.
pub fn parse(text: &str) -> Result<Vec<Rule>, String> {
    let mut out = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let parts: Vec<&str> = line.split('|').map(str::trim).collect();
        let [language, from, to] = parts[..] else { return Err(format!("not language|from|to: {line}")) };
        if language.is_empty() || language.len() > 8 || from.is_empty() || to.is_empty() {
            return Err(format!("not language|from|to: {line}"));
        }
        if [from, to].iter().any(|t| t.chars().count() > MAX_WORDS || t.chars().any(char::is_control)) {
            return Err(format!("each side has at most {MAX_WORDS} characters: {line}"));
        }
        out.push(Rule { language: language.to_lowercase(), from: from.into(), to: to.into() });
        if out.len() > MAX_RULES {
            return Err(format!("at most {MAX_RULES} rules"));
        }
    }
    Ok(out)
}

static ON: AtomicBool = AtomicBool::new(false);
static RULES: RwLock<Vec<Rule>> = RwLock::new(Vec::new());

thread_local! {
    static TYPED: Cell<bool> = const { Cell::new(false) };
}

/// The rules to show texts by from now on, in the order they are tried. Whether they were
/// others before; text drawn once then has to be drawn again (`words::generation` counts it).
pub fn set(rules: Vec<Rule>) -> bool {
    let mut held = RULES.write().unwrap_or_else(|e| e.into_inner());
    if *held == rules {
        return false;
    }
    ON.store(!rules.is_empty(), Ordering::Relaxed);
    *held = rules;
    drop(held);
    crate::words::changed();
    true
}

/// Whether these are the rules texts are shown by now.
pub fn are<'a>(rules: impl Iterator<Item = &'a Rule>) -> bool {
    RULES.read().unwrap_or_else(|e| e.into_inner()).iter().eq(rules)
}

/// `text` as it is drawn: with the running mods' words, else as it is.
pub fn shown(text: &str) -> Cow<'_, str> {
    if !ON.load(Ordering::Relaxed) || TYPED.get() {
        return Cow::Borrowed(text);
    }
    replaced(text, &RULES.read().unwrap_or_else(|e| e.into_inner()), crate::words::language())
}

/// Lay out in `f` what a player typed: no words are replaced in it.
pub fn as_typed<R>(f: impl FnOnce() -> R) -> R {
    struct Back(bool);
    impl Drop for Back {
        fn drop(&mut self) {
            TYPED.set(self.0);
        }
    }
    let _back = Back(TYPED.replace(true));
    f()
}

fn lower(c: char) -> char {
    if c.is_ascii() {
        c.to_ascii_lowercase()
    } else {
        c.to_lowercase().next().unwrap_or(c)
    }
}

/// Whether a word goes on from `a` to `b`: both letters or figures of a script that puts
/// spaces between words. Chinese, Japanese and Korean take their endings without one.
fn joined(a: Option<char>, b: Option<char>) -> bool {
    let part = |c: char| (c as u32) < 0x1100 && (c.is_alphanumeric() || c == '_');
    a.is_some_and(part) && b.is_some_and(part)
}

/// The end of `from` in `text` where it starts at byte `at`, the case not minded.
fn end_of(text: &str, at: usize, from: &str) -> Option<usize> {
    let mut rest = text[at..].char_indices();
    let mut end = at;
    for want in from.chars() {
        let (i, c) = rest.next()?;
        if lower(c) != lower(want) {
            return None;
        }
        end = at + i + c.len_utf8();
    }
    (!joined(from.chars().next_back(), text[end..].chars().next())).then_some(end)
}

/// `to` in the case `found` was written in: all capitals, or its first letter a capital;
/// else as the rule has it. Word by word where both have as many.
fn in_case_of(found: &str, to: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (found.split(' ').collect(), to.split(' ').collect());
    if a.len() > 1 && a.len() == b.len() {
        return a.iter().zip(&b).map(|(f, t)| in_case_of(f, t)).collect::<Vec<_>>().join(" ");
    }
    let mut letters = found.chars().filter(|c| c.is_alphabetic());
    let first = letters.next().is_some_and(char::is_uppercase);
    let mut others = letters.peekable();
    if first && others.peek().is_some() && others.all(char::is_uppercase) {
        return to.to_uppercase();
    }
    let mut chars = to.chars();
    match chars.next() {
        Some(c) if first => c.to_uppercase().chain(chars).collect(),
        _ => to.to_string(),
    }
}

/// [`shown`] by given rules: at each place the first rule that fits.
fn replaced<'a>(text: &'a str, rules: &[Rule], language: &str) -> Cow<'a, str> {
    let mut out = String::new();
    let (mut kept, mut skip, mut before) = (0, 0, None);
    for (at, c) in text.char_indices() {
        if at < skip {
            before = Some(c);
            continue;
        }
        let l = lower(c);
        let hit = rules.iter().find_map(|r| {
            let first = r.from.chars().next()?;
            if lower(first) != l || joined(before, Some(first)) || (r.language != ANY && r.language != language) {
                return None;
            }
            end_of(text, at, &r.from).map(|end| (r, end))
        });
        if let Some((r, end)) = hit {
            out.push_str(&text[kept..at]);
            out.push_str(&in_case_of(&text[at..end], &r.to));
            (kept, skip) = (end, end);
        }
        before = Some(c);
    }
    if kept == 0 {
        return Cow::Borrowed(text);
    }
    out.push_str(&text[kept..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> Vec<Rule> {
        parse(concat!(
            "de|Turbo-Modus|Schongang\n",
            "*|Turbo mode|gentle mode\n",
            "de|Turbo|Schongang\n",
            "ru|режим турбо|режим отдыха\n",
            "ru|турбо|отдых\n",
            "ko|터보|휴식\n",
            "en|Turbo|gentle\n",
        ))
        .unwrap()
    }

    fn show(text: &str, language: &str) -> String {
        replaced(text, &rules(), language).into_owned()
    }

    #[test]
    fn words_are_replaced_in_the_case_they_stand_in() {
        assert_eq!(show("Turbo mode", "en"), "Gentle mode");
        assert_eq!(show("Turbo Mode", "en"), "Gentle Mode");
        assert_eq!(show("TURBO MODE: ON", "en"), "GENTLE MODE: ON");
        assert_eq!(show("In turbo, (turbo) and Turbo.", "en"), "In gentle, (gentle) and Gentle.");
        assert_eq!(show("Der Turbo-Modus ist an", "de"), "Der Schongang ist an");
        assert_eq!(show("TURBO-MODUS", "de"), "SCHONGANG");
    }

    #[test]
    fn only_whole_words_and_the_players_language_count() {
        // A setting's or a script's name stays.
        assert_eq!(show("(bTurboTweaks) SetTurbo turbos turbo_x", "en"), "(bTurboTweaks) SetTurbo turbos turbo_x");
        // English game text while NVForever's own words are German.
        assert_eq!(show("In Turbo Mode", "de"), "In Gentle Mode");
        assert_eq!(show("Turbo", "fr"), "Turbo");
        assert_eq!(show("Turbo Mode", "fr"), "Gentle Mode");
        assert_eq!(show("Режим турбо, в турбо", "ru"), "Режим отдыха, в отдых");
        // Endings joined on without a space.
        assert_eq!(show("터보에서만", "ko"), "휴식에서만");
        assert!(matches!(replaced("nothing here", &rules(), "en"), Cow::Borrowed(_)));
    }

    #[test]
    fn a_text_of_rules_is_read_or_refused() {
        assert_eq!(parse("").unwrap(), []);
        assert_eq!(parse(" DE | a b | c \n\n").unwrap(), [Rule { language: "de".into(), from: "a b".into(), to: "c".into() }]);
        for bad in ["a|b", "a|b|c|d", "|b|c", "de||c", "de|b|"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert!(parse(&format!("de|{}|b", "a".repeat(MAX_WORDS + 1))).is_err());
        assert!(parse(&"de|a|b\n".repeat(MAX_RULES)).is_ok());
        assert!(parse(&"de|a|b\n".repeat(MAX_RULES + 1)).is_err());
    }
}
