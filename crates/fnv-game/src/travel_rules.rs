//! `SetFastTravelBlocked`: a code mod turns fast travel off (docs/codemods/api-0.4.md, "Fast
//! travel"). Beside EnableFastTravel's switch, which is the game's own and saved: each
//! running mod holds its own word, it ends with the mod, and no save holds it [design].

use crate::game::Game;
use fnv_script::vm::XVal;
use std::collections::BTreeMap;

/// The most characters the text may have.
pub const MAX_TEXT: usize = 160;

/// Every running mod's block, with what the map says.
#[derive(Debug, Default)]
pub struct TravelRules(BTreeMap<u64, String>);

impl TravelRules {
    /// The map's words while a mod blocks fast travel (empty: the game's own words).
    pub fn blocked(&self) -> Option<&str> {
        self.0.values().next().map(String::as_str)
    }

    pub fn release(&mut self, instance: u64) {
        self.0.remove(&instance);
    }

    /// A mod's call, or `None` when the name is another's.
    pub fn call(&mut self, instance: u64, name: &str, args: &[XVal]) -> Option<Result<XVal, String>> {
        if !name.eq_ignore_ascii_case("SetFastTravelBlocked") {
            return None;
        }
        let text = match args {
            [XVal::Num(n)] if *n == 0.0 => {
                self.release(instance);
                return Some(Ok(XVal::Num(1.0)));
            }
            [XVal::Num(n)] if *n == 1.0 => String::new(),
            [XVal::Num(n), XVal::Str(t)] if *n == 1.0 && t.chars().count() <= MAX_TEXT && !t.chars().any(char::is_control) => t.clone(),
            _ => return Some(Err("SetFastTravelBlocked takes 0, or 1 and a text of up to 160 characters".into())),
        };
        self.0.insert(instance, text);
        Some(Ok(XVal::Num(1.0)))
    }
}

impl Game<'_> {
    /// Whether a script (EnableFastTravel 0) or a code mod has fast travel turned off.
    pub fn travel_blocked(&self) -> bool {
        self.player.fast_travel.travel_disabled || self.gaps.travel_rules.blocked().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_is_each_mods_own_and_ends_with_it() {
        let mut t = TravelRules::default();
        let on = |s: &str| [XVal::Num(1.0), XVal::Str(s.into())];
        assert_eq!(t.blocked(), None);
        t.call(1, "SetFastTravelBlocked", &on("On foot")).unwrap().unwrap();
        t.call(2, "setfasttravelblocked", &[XVal::Num(1.0)]).unwrap().unwrap();
        assert_eq!(t.blocked(), Some("On foot"));
        t.release(1);
        assert_eq!(t.blocked(), Some(""));
        t.call(2, "SetFastTravelBlocked", &[XVal::Num(0.0)]).unwrap().unwrap();
        assert_eq!(t.blocked(), None);
        assert!(t.call(2, "SetFastTravelBlocked", &[XVal::Num(3.0)]).unwrap().is_err());
        assert!(t.call(2, "EnableFastTravel", &[]).is_none());
    }
}
