//! What the host's story gives or takes from a co-op guest [design]: it belongs to that host's world, so it is undone when the
//! guest leaves and never written into the guest's own save.
//!
//! - **What counts.** While this game is a guest ([`Game::coop_guest`]), every change a
//!   story script makes to the player's items (AddItem, RemoveItem, RemoveMe, RemoveAllItems
//!   and the script extender's kin), perks (AddPerk, RemovePerk) and spells (AddSpell,
//!   RemoveSpell) is recorded here as a net change ([`CoopStory`]). So are the companion perks
//!   the host's companions give (nvf-play `coop_companions`). Dead Money's collar and
//!   jumpsuit, the gear it takes, Old World Blues' gown: all come from scripts [observed: DM SCPT
//!   0x0100C59E `player.RemoveAllItems`, OWB adds and equips the Patient Gown].
//! - **A story script** is one a quest runs (a mod's quest too: its variables and stages are
//!   the guest's own again in its save, so what goes with them must go back as well), a
//!   challenge's reward, or a script of the official masters, with every function these call,
//!   now or later ([`Game::story_scripts`], `crate::delayed`) [design].
//! - **The guest's own scripts** are all others: a mod's event handlers, key functions, script
//!   files and objects, and the scripts of a carried item, an effect and an ammunition, the
//!   official ones too. Those go with the character, so what they use up stays used and what
//!   they make stays made, as the cap from a bottle the guest drank [design, #11358]. What is
//!   still kept of them:
//!   - using up what the story gave, that much less is taken back ([`CoopStory::used_own`]);
//!   - a perk or spell one of them gives and the story ends, or the other way round, is as it
//!     was before both ([`CoopStory::own_perk`], [`CoopStory::own_spell`]);
//!   - the whole inventory taken from the player (RemoveAllItems and its kin) is given back,
//!     less what one of these scripts or the story brought back during the visit
//!     ([`CoopStory::record_own_all`]): where it was put is no part of the guest's save.
//! - **Hand-outs count too** ([`HandOut`]): what the host's quest scripts hand out and
//!   this guest took (`crate::coop_rewards::Gift`: items, notes, Caravan cards) is
//!   recorded with the quest and stage that gave it. It goes with the rest of the story
//!   when the guest leaves, unless this character claimed that stage with the host
//!   (`Game::coop_story_to_undo`): the guest's own save holds what its own game's story
//!   reaches, not what it merely saw in the host's quest log [design: only progress made together reaches the own save,
//!   docs/design/coop-shared-progress.md §2 "other story items are taken back
//!   when it leaves"].
//! - **What does not.** What the player picks up, buys, loots or is paid, its XP, and
//!   the rewards shared when the host finishes a quest (`crate::coop_rewards`): XP and
//!   caps are the character's (a quest the guest does not hold still pays it) [design: normal loot and rewards the guest earns stay]. The console's lines do not count either
//!   (the player's own), except under the test aid that makes them (`console_counts`).
//! - **Undoing it** ([`CoopStory::undo_on`]): the guest's own save is its game as it was
//!   when it joined with the character as it is now (`GameSnapshot::with_character_of`).
//!   Before that, the character has the story's changes taken back: items given are
//!   removed (up to what is still carried, the units most like the given ones first, so
//!   the guest's own modded or worn copy stays as it is, #9521), items taken are given back with their
//!   condition and mods, perks go back to the rank they had, spells added are removed and
//!   spells removed come back. Nothing is undone in the running game: the guest is still
//!   in the host's world [design].
//! - **Telling the guest** ([`Undone::items`], [`CoopStory::untold`]): what a save left
//!   behind is named to the player once per item, not at every autosave (nvf-play `save`)
//!   [design, #9521].
//! - Not kept in saves: a guest's game that loads starts with nothing recorded, and the
//!   save it loaded had none of it [design].

use crate::Game;
use fnv_sim::inventory::Extra;
use fnv_sim::FormId;
use std::collections::{BTreeMap, BTreeSet};

/// What a hand-out gave this guest (module notes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandOutKind {
    /// An item in the inventory.
    Item,
    /// A note filed with the player's notes.
    Note,
    /// A Caravan card joined to the player's cards.
    Card,
}

/// One thing the host's quests handed this guest, with what gave it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandOut {
    pub item: FormId,
    pub count: i32,
    pub kind: HandOutKind,
    /// The quest whose script gave it, and the stage then (`crate::coop_rewards::Gift`).
    pub quest: Option<FormId>,
    pub stage: Option<i32>,
}

/// The host's story's net changes to the guest's player (see the module notes).
#[derive(Debug, Clone, Default)]
pub struct CoopStory {
    /// What the host's quests handed out and this guest took, in order.
    pub hand_outs: Vec<HandOut>,
    /// Direct grants in a shared terminal stage. Their inventory changes
    /// are already in `items`, with the exact condition needed for undo.
    pub terminal_grants: Vec<(HandOut, Extra)>,
    /// Items by base form and extra data (not equipped), net count added (taken: < 0).
    pub items: Vec<(FormId, Extra, i32)>,
    /// How many of the items recorded as taken the guest's own scripts took with a whole
    /// inventory and have not given back ([`CoopStory::record_own_all`]).
    pub(crate) own_taken: BTreeMap<FormId, i32>,
    /// Perks changed, with the rank the player had before the first change.
    pub perks: BTreeMap<FormId, u8>,
    /// Spells added (true) or removed (false), net.
    pub spells: BTreeMap<FormId, bool>,
    /// Perks the guest's own scripts changed before the story did, with the rank before that.
    pub(crate) own_perks: BTreeMap<FormId, u8>,
    /// As `own_perks`: spells the guest's own scripts added (true) or removed (false).
    pub(crate) own_spells: BTreeMap<FormId, bool>,
    /// Items the story put on the player (equipped, maybe locked on) that the guest
    /// carried before: only taken off and unlocked in the guest's save ([`CoopStory::story_gear`]).
    pub unequip: BTreeSet<FormId>,
    /// Test aid: the console's lines count as the story's.
    pub console_counts: bool,
    /// Inside a call whose changes are recorded as a whole ([`Game::watch_items`]).
    pub(crate) recording: bool,
    /// The items the guest was told its own save leaves out ([`CoopStory::untold`]).
    pub told: BTreeSet<FormId>,
    /// Whether what Doc Mitchell gives was seen to in this run (`crate::coop_opening`):
    /// given, or found not to be owed.
    pub opening_kit: bool,
}

/// What [`CoopStory::undo_on`] took back.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Undone {
    /// Every change, for the log.
    pub log: Vec<String>,
    /// The items, notes and Caravan cards taken from the character, with how many.
    pub items: Vec<(FormId, i32)>,
}

impl Undone {
    fn took(&mut self, item: FormId, n: i32) {
        match self.items.iter_mut().find(|(i, _)| *i == item) {
            Some(g) => g.1 += n,
            None => self.items.push((item, n)),
        }
    }
}

/// How many of an item with the same extra data (not equipped).
pub type Group = (FormId, Extra, i32);

/// The player's items now, by base form and extra data (not equipped).
pub fn player_groups(g: &Game) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    if let Some(inv) = g.world.peek(FormId::PLAYER_REF).and_then(|r| r.inventory.as_ref()) {
        for (item, extra, n) in inv.groups() {
            add_group(&mut out, item, Extra { equipped: false, ..extra }, n);
        }
    }
    out
}

/// What differs from `before` to `after`, as net counts.
fn changes(before: &[Group], after: &[Group]) -> Vec<Group> {
    let count = |list: &[Group], item: FormId, extra: &Extra| list.iter().find(|(i, e, _)| *i == item && e == extra).map_or(0, |g| g.2);
    let mut out: Vec<Group> = after.iter().map(|&(item, extra, n)| (item, extra, n - count(before, item, &extra))).collect();
    out.extend(before.iter().filter(|(i, e, _)| count(after, *i, e) == 0).map(|&(item, extra, n)| (item, extra, -n)));
    out.retain(|g| g.2 != 0);
    out
}

fn add_group(list: &mut Vec<Group>, item: FormId, extra: Extra, n: i32) {
    match list.iter_mut().find(|(i, e, _)| *i == item && *e == extra) {
        Some(g) => g.2 += n,
        None => list.push((item, extra, n)),
    }
    list.retain(|g| g.2 != 0);
}

impl CoopStory {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.perks.is_empty() && self.spells.is_empty() && self.unequip.is_empty() && self.hand_outs.is_empty()
    }

    /// The items of `taken` ([`Undone::items`]) the guest was not told of yet; they count
    /// as told from here on.
    pub fn untold(&mut self, taken: &[(FormId, i32)]) -> Vec<(FormId, i32)> {
        taken.iter().copied().filter(|&(item, _)| self.told.insert(item)).collect()
    }

    /// Record a hand-out this guest took.
    pub fn record_hand_out(&mut self, h: HandOut) {
        self.hand_outs.push(h);
    }

    /// `n` of `item` went back while the guest is still here (`crate::coop_loans`): the
    /// newest hand-outs of it are not to be undone again.
    pub fn returned(&mut self, item: FormId, mut n: i32) {
        for h in self.hand_outs.iter_mut().rev().filter(|h| h.kind == HandOutKind::Item && h.item == item) {
            let c = h.count.min(n);
            h.count -= c;
            n -= c;
        }
        self.hand_outs.retain(|h| h.kind != HandOutKind::Item || h.count > 0);
        // A gift matched to a local terminal grant is in the net change
        // instead. Retire only the positive change, never create a refund.
        if n > 0 {
            for (h, extra) in self.terminal_grants.iter_mut().rev().filter(|(h, _)| h.item == item) {
                if let Some((_, _, net)) = self.items.iter_mut().find(|(i, e, _)| *i == item && *e == *extra) {
                    let c = n.min(h.count).min((*net).max(0));
                    *net -= c;
                    h.count -= c;
                    n -= c;
                }
            }
            self.terminal_grants.retain(|(h, _)| h.count > 0);
            self.items.retain(|g| g.2 != 0);
        }
    }

    /// This record with the hand-outs `earned` returns true for left out (they stay in
    /// the character), and the items among the rest turned into given items, so
    /// [`CoopStory::undo_on`] takes those back like the story's own. Notes and cards stay
    /// hand-outs: they are not inventory.
    pub fn with_hand_outs_settled(&self, earned: impl Fn(&HandOut) -> bool) -> CoopStory {
        let mut s = self.clone();
        s.hand_outs.clear();
        // A local AddItem can cover some or all of the host's Gift.
        // Keep only the claimed part of a positive net change. Never create a refund.
        for (h, extra) in std::mem::take(&mut s.terminal_grants) {
            if !earned(&h) {
                continue;
            }
            if let Some((_, _, n)) = s.items.iter_mut().find(|(i, e, _)| *i == h.item && *e == extra) {
                *n -= h.count.min((*n).max(0));
            }
        }
        s.items.retain(|g| g.2 != 0);
        for h in &self.hand_outs {
            if earned(h) {
                continue;
            }
            match h.kind {
                HandOutKind::Item => add_group(&mut s.items, h.item, Extra::default(), h.count),
                HandOutKind::Note | HandOutKind::Card => s.hand_outs.push(*h),
            }
        }
        s
    }

    /// Record the change from `before` to `after` (the player's items around a script call).
    pub fn record_items(&mut self, before: &[Group], after: &[Group]) {
        for (item, extra, n) in changes(before, after) {
            add_group(&mut self.items, item, extra, n);
        }
    }

    /// The guest's own script moved a whole inventory, the player's items from `before` to
    /// `after`: what left the player is recorded as taken, and what came to it only as far as
    /// it makes up for something taken before.
    pub fn record_own_all(&mut self, before: &[Group], after: &[Group]) {
        for (item, extra, n) in changes(before, after) {
            let owed = self.owed(item);
            if n < 0 {
                add_group(&mut self.items, item, extra, n);
                let more = self.owed(item) - owed;
                if more > 0 {
                    *self.own_taken.entry(item).or_default() += more;
                }
            } else {
                self.brought_back(item, &[extra], n.min(owed));
            }
        }
    }

    /// How many of `item` are recorded as taken from the player.
    fn owed(&self, item: FormId) -> i32 {
        self.items.iter().filter(|g| g.0 == item && g.2 < 0).map(|g| -g.2).sum()
    }

    /// `n` of `item` taken before are with the player again: of the same condition and mods
    /// (`extras`) first, then any, as a move may have changed its owner.
    fn brought_back(&mut self, item: FormId, extras: &[Extra], mut n: i32) {
        for same in [true, false] {
            for (_, extra, owed) in self.items.iter_mut().filter(|g| g.0 == item && g.2 < 0) {
                if n > 0 && same == extras.contains(extra) {
                    let back = n.min(-*owed);
                    *owed += back;
                    n -= back;
                    if let Some(own) = self.own_taken.get_mut(&item) {
                        *own -= back;
                    }
                }
            }
        }
        self.items.retain(|g| g.2 != 0);
        self.own_taken.retain(|_, own| *own > 0);
    }

    /// The guest's own script changed the player's items from `before` to `after`: what it
    /// used up of an item the story gave or handed out is not to be taken back again, of the
    /// same condition and mods first. What it gives of an item such a script took with a whole
    /// inventory makes up for that: the save would have it twice.
    pub fn used_own(&mut self, before: &[Group], after: &[Group]) {
        let changed = changes(before, after);
        let mut used: BTreeMap<FormId, i32> = BTreeMap::new();
        for &(item, _, n) in &changed {
            *used.entry(item).or_default() -= n;
        }
        for (item, mut left) in used {
            if left < 0 {
                let back = self.own_taken.get(&item).copied().unwrap_or(0).min(-left).min(self.owed(item));
                let extras: Vec<Extra> = changed.iter().filter(|(i, _, n)| *i == item && *n > 0).map(|c| c.1).collect();
                self.brought_back(item, &extras, back);
                continue;
            }
            for same in [true, false] {
                for (_, extra, given) in self.items.iter_mut().filter(|g| g.0 == item && g.2 > 0) {
                    if left > 0 && same == changed.iter().any(|(i, e, n)| *i == item && *e == *extra && *n < 0) {
                        let n = left.min(*given);
                        *given -= n;
                        left -= n;
                    }
                }
            }
            if left > 0 {
                self.returned(item, left);
            }
        }
        self.items.retain(|g| g.2 != 0);
    }

    /// Story gear put on the guest without a script function (scene-stalls'
    /// `Game::follow_story_gear`, the host's DLC outfit): `added` when this game gave the
    /// item (one is taken back in the guest's save), else the guest had one already and
    /// it is only taken off and unlocked there.
    pub fn story_gear(&mut self, item: FormId, added: bool) {
        if added {
            add_group(&mut self.items, item, Extra::default(), 1);
        }
        self.unequip.insert(item);
    }

    /// Record a perk change: `before` is the rank the player had just before it.
    pub fn record_perk(&mut self, perk: FormId, before: u8) {
        self.perks.entry(perk).or_insert(before);
    }

    /// The guest's own script changed a perk that had rank `before`.
    pub fn own_perk(&mut self, perk: FormId, before: u8) {
        if !self.perks.contains_key(&perk) {
            self.own_perks.entry(perk).or_insert(before);
        }
    }

    /// The guest's own script added (`added`) or removed a spell.
    pub fn own_spell(&mut self, spell: FormId, added: bool) {
        if !self.spells.contains_key(&spell) {
            self.own_spells.entry(spell).or_insert(added);
        }
    }

    /// Record a spell added (`added`) or removed.
    pub fn record_spell(&mut self, spell: FormId, added: bool) {
        match self.spells.get(&spell) {
            Some(&was) if was != added => {
                self.spells.remove(&spell);
            }
            _ => {
                self.spells.insert(spell, added);
            }
        }
    }

    /// This record without what `keep` keeps (P5: the unique rewards of quests the guest
    /// claimed a stage of, `crate::coop_uniques`): items given and perks and spells added
    /// that are kept are left out, so [`CoopStory::undo_on`] leaves them on the character.
    /// What the story took is still given back.
    pub fn without(&self, keep: impl Fn(FormId) -> bool) -> CoopStory {
        let mut s = self.clone();
        s.items.retain(|&(item, _, n)| n <= 0 || !keep(item));
        s.unequip.retain(|item| !keep(*item));
        s.perks.retain(|&perk, _| !keep(perk));
        s.spells.retain(|&spell, &mut added| !added || !keep(spell));
        s
    }

    /// Take the story's changes back from the player of `s` (a snapshot of the game as
    /// it is now; see the module notes). What was undone.
    pub fn undo_on(&self, s: &mut crate::game::GameSnapshot) -> Undone {
        let p = FormId::PLAYER_REF;
        let mut undone = Undone::default();
        let mut done = Vec::new();
        if let Some(r) = s.sim.refs.get_mut(&p) {
            // Story gear, and a given item locked on (only a script locks one), come off.
            // Another given item's worn units stay worn unless they are taken below: they
            // may be the guest's own (#9521).
            let given = self.items.iter().filter(|g| g.2 > 0).map(|g| g.0);
            let off: BTreeSet<FormId> = given.filter(|i| r.equip_locks.contains_key(i)).chain(self.unequip.iter().copied()).collect();
            for item in &off {
                r.equip_locks.remove(item);
                if let Some(inv) = r.inventory.as_mut() {
                    let n = inv.count(*item);
                    for (e, c) in inv.take(*item, n) {
                        inv.add_extra(*item, c, Extra { equipped: false, ..e });
                    }
                }
            }
            if !self.unequip.is_empty() {
                done.push(format!("{} story items taken off", self.unequip.len()));
            }
        }
        if let Some(inv) = s.sim.refs.get_mut(&p).and_then(|r| r.inventory.as_mut()) {
            for &(item, extra, n) in &self.items {
                if n > 0 {
                    // Given: take it back, those units first, then any of the item.
                    let took: i32 = inv.take_like(item, n, extra).iter().map(|g| g.1).sum();
                    if took > 0 {
                        // Not lent any more either (`crate::coop_loans`).
                        crate::coop_loans::settle(&mut s.player.coop_loans.lent, crate::coop_loans::Loan { item, count: took, quest: None }, true);
                        undone.took(item, took);
                        done.push(format!("{took} x {item} given by the story taken back"));
                    }
                } else if n < 0 {
                    inv.add_extra(item, -n, extra);
                    done.push(format!("{} x {item} the story took given back", -n));
                }
            }
        }
        for h in &self.hand_outs {
            match h.kind {
                HandOutKind::Note => {
                    if s.player.remove_note(h.item) {
                        undone.took(h.item, 1);
                        done.push(format!("note {} the story filed taken back", h.item));
                    }
                }
                HandOutKind::Card => {
                    for _ in 0..h.count.max(1) {
                        if let Some(i) = s.player.caravan.cards.iter().rposition(|c| *c == h.item) {
                            s.player.caravan.cards.remove(i);
                            undone.took(h.item, 1);
                            done.push(format!("Caravan card {} the story gave taken back", h.item));
                        }
                    }
                }
                HandOutKind::Item => {}
            }
        }
        for (&perk, &before) in &self.perks {
            // A perk a script took and gave back (or gave at the rank it had) is as it was; so
            // is one the guest's own script changed and the story changed back.
            let now = s.player.perks.get(&perk).copied().unwrap_or(0);
            if now == before || self.own_perks.get(&perk) == Some(&now) {
                continue;
            }
            match before {
                0 => {
                    s.player.perks.remove(&perk);
                    s.player.perk_order.retain(|&held| held != perk);
                }
                r => {
                    s.player.perks.insert(perk, r);
                    // The story records ranks only. Keep an existing position, or append a restored perk.
                    if !s.player.perk_order.contains(&perk) {
                        s.player.perk_order.push(perk);
                    }
                }
            }
            done.push(format!("perk {perk} back to rank {before}"));
        }
        // Less those the guest's own script had changed the other way first.
        let spells: Vec<(FormId, bool)> = self.spells.iter().map(|(&spell, &added)| (spell, added)).filter(|(spell, added)| self.own_spells.get(spell) != Some(&!added)).collect();
        if let Some(x) = s.extra.get_mut(&p) {
            for &(spell, added) in &spells {
                if added {
                    x.spells.retain(|&q| q != spell);
                } else if !x.spells.contains(&spell) {
                    x.spells.push(spell);
                }
            }
        }
        for (spell, added) in spells {
            if added {
                s.effects.retain(|e| !(e.target == p && e.source == spell && e.worn.is_none()));
            }
            done.push(format!("spell {spell} {}", if added { "the story added removed" } else { "the story removed given back" }));
        }
        undone.log = done;
        undone
    }
}

/// Whose doing it is that a script call changes the player (module notes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangedBy {
    /// Nobody's to keep: no guest's game, the console, or a service the guest asked for.
    Free,
    /// The guest's own script.
    Own,
    /// The guest's own script, with a call that moves a whole inventory.
    OwnAll,
    /// The host's story.
    Story,
}

/// Marks [`CoopStory::recording`] for one call, until the scope ends or a panic unwinds.
struct Recording<'a, 'g>(&'g mut Game<'a>);

impl Drop for Recording<'_, '_> {
    fn drop(&mut self) {
        self.0.coop_story.recording = false;
    }
}

impl Game<'_> {
    /// Whether a script call in `ctx` on the player counts as the host's story (module notes).
    pub fn story_counts(&self, ctx: &crate::functions::Ctx) -> bool {
        self.changed_by(&ctx.unit, ctx.quest) == ChangedBy::Story
    }

    /// Whose doing a call by `unit` is, run by `quest` if any (module notes).
    pub fn changed_by(&self, unit: &str, quest: Option<FormId>) -> ChangedBy {
        // A guest's own purchase is its own (`Game::guest_service`).
        if !self.coop_guest || self.guest_service > 0 {
            ChangedBy::Free
        } else if self.coop_story.console_counts {
            ChangedBy::Story
        } else if unit == "console" {
            ChangedBy::Free
        } else if self.story_runs > 0 || quest.is_some() {
            ChangedBy::Story
        } else {
            ChangedBy::Own
        }
    }

    /// As [`Game::changed_by`] for a call that moves a whole inventory.
    pub(crate) fn all_changed_by(&self, unit: &str, quest: Option<FormId>) -> ChangedBy {
        match self.changed_by(unit, quest) {
            ChangedBy::Own => ChangedBy::OwnAll,
            by => by,
        }
    }

    /// As [`Game::changed_by`] for the script extender's function `name` (lower case);
    /// `Free` for one that gives and takes no items.
    pub(crate) fn changed_by_extender(&self, name: &str, unit: &str, quest: Option<FormId>) -> ChangedBy {
        if !self.coop_guest {
            return ChangedBy::Free;
        }
        match name {
            "additemalt" | "additemownership" | "additemhealthpercentowner" | "removeitemtarget" | "removemeir" | "removemeiralt" => self.changed_by(unit, quest),
            "removeallitemsshowoff" => self.all_changed_by(unit, quest),
            _ => ChangedBy::Free,
        }
    }

    /// Run `f`, an item call by `unit`, and keep what it did to the player's items as `by`
    /// says. Any such call may change them (`container.RemoveAllItems player` gives to the
    /// player), so every one is watched. A call made inside one that is recorded (the OnAdd of
    /// the item it gives) is part of that one, not counted again.
    pub fn watch_items<T>(&mut self, unit: &str, by: ChangedBy, f: impl FnOnce(&mut Self) -> T) -> T {
        if by == ChangedBy::Free || self.coop_story.recording {
            return f(self);
        }
        if by == ChangedBy::Own && self.coop_story.items.is_empty() && self.coop_story.hand_outs.is_empty() {
            return f(self);
        }
        let before = player_groups(self);
        if by == ChangedBy::Own {
            let (items, hand_outs) = (self.coop_story.items.clone(), self.coop_story.hand_outs.clone());
            let r = f(self);
            // A script run inside it that changed the record has kept its part itself.
            if self.coop_story.items == items && self.coop_story.hand_outs == hand_outs {
                let after = player_groups(self);
                self.coop_story.used_own(&before, &after);
            }
            return r;
        }
        self.coop_story.recording = true;
        let run = Recording(self);
        let r = f(&mut *run.0);
        drop(run);
        let after = player_groups(self);
        if before != after {
            match by {
                ChangedBy::OwnAll => self.coop_story.record_own_all(&before, &after),
                _ => self.coop_story.record_items(&before, &after),
            }
            tracing::info!("co-op story: {unit} changed the player's items: {} kinds now recorded", self.coop_story.items.len());
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_story_that_takes_and_gives_back_leaves_nothing() {
        let (gear, collar) = (FormId(0x10), FormId(0x20));
        let worn = Extra { condition: Some(0.5), ..Extra::default() };
        let mut s = CoopStory::default();
        // Dead Money takes the gear ...
        s.record_items(&[(gear, worn, 1)], &[]);
        // ... gives the collar ...
        s.record_items(&[], &[(collar, Extra::default(), 1)]);
        assert_eq!(s.items, vec![(gear, worn, -1), (collar, Extra::default(), 1)]);
        // ... and gives the gear back.
        s.record_items(&[(collar, Extra::default(), 1)], &[(collar, Extra::default(), 1), (gear, worn, 1)]);
        assert_eq!(s.items, vec![(collar, Extra::default(), 1)]);
        // A perk keeps the rank before its first change; a spell added then removed is gone.
        s.record_perk(FormId(0x30), 0);
        s.record_perk(FormId(0x30), 1);
        assert_eq!(s.perks[&FormId(0x30)], 0);
        s.record_spell(FormId(0x40), true);
        s.record_spell(FormId(0x40), false);
        assert!(s.spells.is_empty());
    }

    /// What the guest's own scripts take with a whole inventory and bring back, by whatever
    /// call and with another owner, is in its save once.
    #[test]
    fn what_an_own_script_brings_back_is_not_given_back_again() {
        let (bit, cell) = (FormId(0x10), FormId(0x11));
        let owned = Extra { owner: Some(FormId(0x99)), ..Extra::default() };
        let plain = Extra::default();
        let mut s = CoopStory::default();
        s.record_own_all(&[(bit, owned, 20), (cell, plain, 3)], &[]);
        assert_eq!(s.items, vec![(bit, owned, -20), (cell, plain, -3)]);
        // Some by AddItem or RemoveItemTarget, the rest by RemoveAllItems, without the owner.
        s.used_own(&[], &[(bit, plain, 5)]);
        assert_eq!(s.items, vec![(bit, owned, -15), (cell, plain, -3)]);
        s.record_own_all(&[(bit, plain, 5)], &[(bit, plain, 20)]);
        assert_eq!(s.items, vec![(cell, plain, -3)]);
        assert_eq!(s.own_taken, BTreeMap::from([(cell, 3)]));
        // More than it took is its own gain.
        s.used_own(&[], &[(cell, plain, 10)]);
        assert!(s.items.is_empty() && s.own_taken.is_empty());
        // What the story took is still given back, whatever an own script makes of the kind.
        s.record_items(&[(bit, plain, 4)], &[]);
        s.used_own(&[], &[(bit, plain, 2)]);
        assert_eq!(s.items, vec![(bit, plain, -4)]);
    }

    #[test]
    fn without_leaves_kept_gifts_out_but_still_gives_back_what_was_taken() {
        let (unique, other, taken, perk, spell) = (FormId(0x10), FormId(0x11), FormId(0x12), FormId(0x30), FormId(0x40));
        let mut s = CoopStory::default();
        s.record_items(&[(taken, Extra::default(), 1)], &[(unique, Extra::default(), 1), (other, Extra::default(), 2)]);
        s.record_perk(perk, 0);
        s.record_spell(spell, true);
        s.story_gear(unique, false);
        let keep = |f: FormId| f == unique || f == perk || f == spell || f == taken;
        let w = s.without(keep);
        // The kept unique, perk and spell are not undone; the other gift is, and the
        // item the story took comes back even though `keep` names it.
        assert_eq!(w.items, vec![(other, Extra::default(), 2), (taken, Extra::default(), -1)]);
        assert!(w.perks.is_empty() && w.spells.is_empty() && w.unequip.is_empty());
        // Keeping nothing is the record as it was.
        let all = s.without(|_| false);
        assert_eq!((all.items, all.perks, all.spells, all.unequip), (s.items.clone(), s.perks.clone(), s.spells.clone(), s.unequip.clone()));
    }
}
