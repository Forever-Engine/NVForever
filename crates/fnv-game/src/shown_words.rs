//! `SetShownWords`: the words a code mod has the menus show in place of others
//! (docs/codemods/api-0.4.md, "Shown words"). Each running mod holds its own, they end with
//! it, and no save holds them [design]. The engine hands the rules to the fonts
//! (`fnv_util::shown_words`).

use fnv_script::vm::XVal;
use fnv_util::shown_words::{parse, Rule};
use std::collections::BTreeMap;

/// Every running mod's words, by the mod's instance.
#[derive(Debug, Default)]
pub struct ShownWords {
    rules: BTreeMap<u64, Vec<Rule>>,
}

impl ShownWords {
    /// The replacements of every running mod, in the order they are tried.
    pub fn rules(&self) -> impl Iterator<Item = &Rule> {
        self.rules.values().flatten()
    }

    pub fn release(&mut self, instance: u64) {
        self.rules.remove(&instance);
    }

    /// A mod's call, or `None` when the name is another's.
    pub fn call(&mut self, instance: u64, name: &str, args: &[XVal]) -> Option<Result<XVal, String>> {
        name.eq_ignore_ascii_case("SetShownWords").then(|| self.set(instance, args).map(|()| XVal::Num(1.0)))
    }

    fn set(&mut self, instance: u64, args: &[XVal]) -> Result<(), String> {
        let [XVal::Str(text)] = args else { return Err("SetShownWords takes one text of lines language|from|to".into()) };
        let rules = parse(text).map_err(|why| format!("SetShownWords: {why}"))?;
        if rules.is_empty() {
            self.rules.remove(&instance);
        } else {
            self.rules.insert(instance, rules);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &mut ShownWords, instance: u64, text: &str) -> Result<XVal, String> {
        s.call(instance, "setshownwords", &[XVal::Str(text.into())]).unwrap()
    }

    #[test]
    fn words_are_each_mods_own_and_end_with_it() {
        let mut s = ShownWords::default();
        assert!(s.call(1, "GetPlayerName", &[]).is_none());
        words(&mut s, 1, "en|Turbo|Gentle").unwrap();
        words(&mut s, 2, "en|Slow|Fast\nde|Slow|Schnell").unwrap();
        assert_eq!(s.rules().map(|r| r.to.as_str()).collect::<Vec<_>>(), ["Gentle", "Fast", "Schnell"]);
        // A bad text changes nothing.
        assert!(words(&mut s, 1, "Turbo").is_err());
        assert!(s.call(1, "SetShownWords", &[]).unwrap().is_err());
        assert_eq!(s.rules().count(), 3);
        words(&mut s, 1, "").unwrap();
        assert_eq!(s.rules().count(), 2);
        s.release(2);
        assert_eq!(s.rules().count(), 0);
    }
}
