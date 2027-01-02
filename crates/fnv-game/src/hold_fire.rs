//! `SetHoldFire`: a code mod has an actor hold its fire (docs/codemods/api-0.4.md, "Holding
//! fire"). Each running mod holds its own actors, they are free again when it ends, and
//! no save holds it [design].

use crate::game::Game;
use fnv_sim::FormId;
use std::collections::BTreeMap;

/// The most actors one mod may have hold their fire.
pub const MOST: usize = 64;

/// How an actor holds its fire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Hold {
    /// It goes crouched.
    pub sneak: bool,
    /// It has its weapon out for this one, and turns to it where a mod's order has it stand.
    pub target: Option<FormId>,
    /// Farther than this many units, no one but the player and who already fights notices it
    /// ([`HoldFire::unseen`]). 0: it is noticed as anyone.
    pub unseen: u32,
}

/// Every running mod's actors.
#[derive(Debug, Default)]
pub struct HoldFire(BTreeMap<u64, BTreeMap<FormId, Hold>>);

impl HoldFire {
    fn of(&self, actor: FormId) -> impl Iterator<Item = &Hold> {
        self.0.values().filter_map(move |m| m.get(&actor))
    }

    pub fn holds(&self, actor: FormId) -> bool {
        self.of(actor).next().is_some()
    }

    pub fn sneaks(&self, actor: FormId) -> bool {
        self.of(actor).any(|h| h.sneak)
    }

    pub fn target(&self, actor: FormId) -> Option<FormId> {
        self.of(actor).find_map(|h| h.target)
    }

    /// Whether `detector` does not notice the held `target` at `distance`: `fights` is whether the
    /// detector is in a fight, not merely searching. The nearest of the mods' distances counts.
    pub fn unseen(&self, detector: FormId, target: FormId, distance: f64, fights: bool) -> bool {
        !fights && detector != FormId::PLAYER_REF && self.of(target).any(|h| h.unseen > 0 && distance > f64::from(h.unseen))
    }

    /// `None` lets the actor go.
    pub fn set(&mut self, instance: u64, actor: FormId, hold: Option<Hold>) -> Result<(), String> {
        let mine = self.0.entry(instance).or_default();
        match hold {
            Some(_) if mine.len() >= MOST && !mine.contains_key(&actor) => return Err(format!("SetHoldFire: this mod already holds {MOST} actors")),
            Some(h) => drop(mine.insert(actor, h)),
            None => drop(mine.remove(&actor)),
        }
        if mine.is_empty() {
            self.0.remove(&instance);
        }
        Ok(())
    }

    pub fn release(&mut self, instance: u64) {
        self.0.remove(&instance);
    }
}

impl Game<'_> {
    /// SetHoldFire for a code mod's instance; [`Game::code_mod_purge_boxes`] ends it with the
    /// instance. Letting go is never refused.
    pub fn code_mod_set_hold_fire(&mut self, instance_id: u64, actor: FormId, hold: Option<Hold>) -> Result<(), String> {
        let base = crate::functions::base_of(self, actor).and_then(|b| self.data.sig(b));
        let person_or_creature = matches!(base.as_ref(), Some(b"NPC_") | Some(b"CREA"));
        if hold.is_some() && (actor == FormId::PLAYER_REF || self.is_coop_actor(actor) || !person_or_creature || self.is_dead(actor)) {
            return Err("SetHoldFire needs a living actor that is not a player".into());
        }
        self.gaps.hold_fire.set(instance_id, actor, hold)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_actor_holds_fire_until_every_mod_lets_go() {
        let (a, foe) = (FormId(0x100), FormId(0x200));
        let mut h = HoldFire::default();
        h.set(1, a, Some(Hold { sneak: true, target: None, unseen: 0 })).unwrap();
        h.set(2, a, Some(Hold { sneak: false, target: Some(foe), unseen: 0 })).unwrap();
        assert!(h.holds(a) && h.sneaks(a) && !h.holds(foe));
        assert_eq!(h.target(a), Some(foe));
        h.set(1, a, None).unwrap();
        assert!(h.holds(a) && !h.sneaks(a));
        h.release(2);
        assert!(!h.holds(a) && h.target(a).is_none());
        for n in 0..MOST as u32 {
            h.set(3, FormId(n + 1), Some(Hold::default())).unwrap();
        }
        assert!(h.set(3, FormId(0x9999), Some(Hold::default())).is_err());
        h.set(3, FormId(1), Some(Hold { sneak: true, target: None, unseen: 0 })).unwrap();
        assert!(h.set(3, FormId(0x9999), None).is_ok());
    }

    #[test]
    fn a_held_actor_is_unnoticed_beyond_its_distance_by_who_does_not_fight() {
        let (a, foe) = (FormId(0x101), FormId(0x202));
        let mut h = HoldFire::default();
        h.set(1, a, Some(Hold::default())).unwrap();
        assert!(!h.unseen(foe, a, 2000.0, false), "not asked for");
        h.set(1, a, Some(Hold { unseen: 400, ..Hold::default() })).unwrap();
        assert!(h.unseen(foe, a, 2000.0, false));
        assert!(!h.unseen(foe, a, 400.0, false), "close by");
        assert!(!h.unseen(foe, a, 2000.0, true), "already fighting");
        assert!(!h.unseen(FormId::PLAYER_REF, a, 2000.0, false), "the player");
        assert!(!h.unseen(a, foe, 2000.0, false), "only the held one");
        h.set(1, a, None).unwrap();
        assert!(!h.unseen(foe, a, 2000.0, false), "let go");
    }
}
