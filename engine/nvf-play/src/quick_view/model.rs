//! Data model and combat/gear/aid/crafting calculations for Quick View [design].

use crate::menu::model::Row;
use crate::pipboy::items::{card_damage, card_dt, shots_per_second};
use crate::sim::SimState;
use fnv_combat::damage::{
    melee_damage_av, skill_bonus, unarmed_damage_av, AttackKind, PerkHooks,
};
use fnv_combat::data::WeaponStats;
use fnv_combat::spread::{actor_spread, deviation_deg, Stance};
use fnv_combat::tuning::Rules;
use fnv_combat::vats::shot_ap_cost;
use fnv_sim::forms::ItemKind;
use fnv_sim::FormId;

/// Presentation mode driven by held keys:
/// - `Hover`: default compact glanceable comparison.
/// - `Inspect`: hold `I` for the unified 2-column Master Panel + passive graph/diagram.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ViewMode {
    #[default]
    Hover,
    Inspect,
}

/// Pure weapon performance numbers (pre-armour, body shot, perfect accuracy) [design].
#[derive(Clone, Debug, PartialEq)]
pub struct WeaponCalc {
    pub name: String,
    pub kind: AttackKind,
    pub is_thrown: bool,
    pub normal: f32,
    pub critical: f32,
    pub sneak: f32,
    pub base_crit: f32,
    pub crit_mult: f32,
    pub crit_chance: f32,
    pub crit_bonus: f32,
    pub mean_shot: f32,
    pub fire_rate: f32,
    pub clip_size: u32,
    pub reload_time: f32,
    pub burst_dps: f32,
    pub sustained_dps: f32,
    pub mag_damage: f32,
    pub hip_spread_deg: f32,
    pub aim_spread_deg: f32,
    pub ap_cost: f32,
}

/// Group diameter in cm at 25 m for a full spread angle in degrees.
pub fn group_cm_at_25m(deg: f32) -> i32 {
    (5000.0 * (deg.to_radians() / 2.0).tan()).round() as i32
}

/// Whether higher values of actor value `code` are desirable (false for Rads/Needs).
pub fn higher_is_better_av(code: u16) -> bool {
    !matches!(
        code,
        fnv_game::aid::RAD_LEVEL
            | fnv_game::aid::DEHYDRATION
            | fnv_game::aid::HUNGER
            | fnv_game::aid::SLEEP_DEPRIVATION
    )
}

/// Governing SPECIAL actor value for a FNV skill code (`BARTER..=UNARMED`), if any.
fn governing_special(skill_code: u16) -> Option<u16> {
    use fnv_game::actor_values::*;
    match skill_code {
        BARTER | SPEECH => Some(CHARISMA),
        BIG_GUNS | SURVIVAL | UNARMED => Some(ENDURANCE),
        ENERGY_WEAPONS | EXPLOSIVES | LOCKPICK => Some(PERCEPTION),
        MEDICINE | REPAIR | SCIENCE => Some(INTELLIGENCE),
        MELEE_WEAPONS => Some(STRENGTH),
        GUNS | SNEAK => Some(AGILITY),
        _ => None,
    }
}

/// Whether a `WeaponCalc` pair has any meaningful displayed combat difference.
pub fn weapon_calc_changed(a: &WeaponCalc, b: &WeaponCalc) -> bool {
    (a.normal.round() - b.normal.round()).abs() >= 0.5
        || (a.critical.round() - b.critical.round()).abs() >= 0.5
        || (a.sneak.round() - b.sneak.round()).abs() >= 0.5
        || (a.crit_chance.round() - b.crit_chance.round()).abs() >= 0.5
        || (a.burst_dps.round() - b.burst_dps.round()).abs() >= 0.5
        || (a.sustained_dps.round() - b.sustained_dps.round()).abs() >= 0.5
        || (a.clip_size > 0 && (a.mag_damage.round() - b.mag_damage.round()).abs() >= 0.5)
        || (a.kind == AttackKind::Gun
            && ((a.hip_spread_deg - b.hip_spread_deg).abs() >= 0.01
                || (a.aim_spread_deg - b.aim_spread_deg).abs() >= 0.01))
}

impl WeaponCalc {
    /// Compute [`WeaponCalc`] from a weapon's stats, condition, player skill, strength,
    /// base crit chance, perks, and optional normal-damage / extra melee/unarmed bonuses [design].
    #[allow(clippy::too_many_arguments)]
    pub fn compute(
        name: String,
        w: &WeaponStats,
        rules: &Rules,
        condition: f32,
        skill: f32,
        strength: f32,
        base_crit: f32,
        perks: &dyn PerkHooks,
        normal_mult: f32,
    ) -> Self {
        Self::compute_with_bonuses(
            name,
            w,
            rules,
            condition,
            skill,
            strength,
            base_crit,
            perks,
            normal_mult,
            0.0,
            0.0,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn compute_with_bonuses(
        name: String,
        w: &WeaponStats,
        rules: &Rules,
        condition: f32,
        skill: f32,
        strength: f32,
        base_crit: f32,
        perks: &dyn PerkHooks,
        normal_mult: f32,
        melee_damage_bonus: f32,
        unarmed_damage_bonus: f32,
    ) -> Self {
        let kind = AttackKind::of(w);
        let is_thrown = w.anim_type.as_deref().is_some_and(|a| {
            a.contains("Throw") || a.contains("Mine") || a.contains("Grenade")
        });
        let weapon_base =
            w.base_damage.max(0) as f32 * w.split_beam_mult.unwrap_or(1.0) * rules.damage_weapon_mult;
        let cond = (1.0
            - (rules.condition_damage_threshold - condition.clamp(0.0, 1.0)).max(0.0)
                * rules.condition_damage_penalty)
            .max(0.0);
        let normal = match kind {
            AttackKind::Gun => card_damage(rules, w, condition, skill, perks) * normal_mult,
            AttackKind::Melee => {
                let raw = (weapon_base * cond * skill_bonus(rules, skill)
                    + melee_damage_av(rules, strength)
                    + melee_damage_bonus)
                    .max(0.0);
                perks.weapon_damage(raw).max(0.0) * normal_mult
            }
            AttackKind::Unarmed => {
                let raw = (weapon_base * cond
                    + unarmed_damage_av(rules, skill)
                    + unarmed_damage_bonus)
                    .max(0.0);
                perks.weapon_damage(raw).max(0.0) * normal_mult
            }
        };
        let crit_mult = if w.automatic && w.fire_rate > 0.0 && !rules.crit_ignores_fire_rate {
            w.crit_mult / w.fire_rate
        } else {
            w.crit_mult
        };
        let raw_crit_chance = base_crit.max(0.0) * crit_mult.max(0.0);
        let crit_chance = perks.crit_chance(raw_crit_chance).clamp(0.0, 100.0);
        let crit_bonus = perks.crit_damage(w.crit_damage as f32).max(0.0) * rules.crit_damage_scale;
        let critical = normal + crit_bonus;
        let sneak_mult = match kind {
            AttackKind::Gun => rules.sneak_mult_gun,
            AttackKind::Melee | AttackKind::Unarmed => rules.sneak_mult_melee,
        };
        let sneak = normal * sneak_mult + crit_bonus;
        let mean_shot = normal + crit_bonus * (crit_chance / 100.0);
        let fire_rate = shots_per_second(w).max(0.01);
        let clip_size = w.clip_size;
        let reload_time = if clip_size > 0 {
            if w.reload_time > 0.0 { w.reload_time } else { 1.5 }
        } else {
            0.0
        };
        let burst_dps = mean_shot * fire_rate;
        let (mag_damage, sustained_dps) = if clip_size > 0 {
            let mag = mean_shot * clip_size as f32;
            let cycle = (clip_size.saturating_sub(1) as f32) / fire_rate + reload_time;
            (mag, if cycle > 0.0 { mag / cycle } else { burst_dps })
        } else {
            (0.0, burst_dps)
        };
        let (hip_spread_deg, aim_spread_deg) = if kind == AttackKind::Gun {
            let hip_stance = Stance { aiming: false, skill, strength, ..Stance::default() };
            let aim_stance = Stance { aiming: true, skill, strength, ..Stance::default() };
            let hip_actor = perks
                .gun_spread(actor_spread(rules, &Default::default(), w, &hip_stance))
                .max(0.0);
            let aim_actor = perks
                .gun_spread(actor_spread(rules, &Default::default(), w, &aim_stance))
                .max(0.0);
            (
                deviation_deg(hip_actor, w.min_spread.max(0.0)),
                deviation_deg(aim_actor, w.min_spread.max(0.0)),
            )
        } else {
            (0.0, 0.0)
        };
        let ap_cost = shot_ap_cost(w, &rules.ap_attack);
        Self {
            name,
            kind,
            is_thrown,
            normal,
            critical,
            sneak,
            base_crit: base_crit.max(0.0),
            crit_mult,
            crit_chance,
            crit_bonus,
            mean_shot,
            fire_rate,
            clip_size,
            reload_time,
            burst_dps,
            sustained_dps,
            mag_damage,
            hip_spread_deg,
            aim_spread_deg,
            ap_cost,
        }
    }

    /// Number of shots fired by `seconds` (starting loaded, first shot at `t = 0.0`).
    pub fn shots_at(&self, seconds: f32) -> u32 {
        let t = seconds.max(0.0);
        if self.clip_size == 0 {
            return 1 + ((t + 1e-5) * self.fire_rate).floor() as u32;
        }
        let cycle = (self.clip_size.saturating_sub(1) as f32) / self.fire_rate + self.reload_time;
        if cycle <= 1e-5 {
            return self.clip_size;
        }
        let cycles = ((t + 1e-5) / cycle).floor() as u32;
        let rem = (t - cycles as f32 * cycle).max(0.0);
        let in_mag = (1 + ((rem + 1e-5) * self.fire_rate).floor() as u32).min(self.clip_size);
        cycles * self.clip_size + in_mag
    }

    /// Expected cumulative damage delivered by `seconds`.
    pub fn damage_at(&self, seconds: f32) -> f32 {
        self.shots_at(seconds) as f32 * self.mean_shot
    }

    /// Elapsed time (seconds) when shot `index` (0-based) is fired.
    pub fn shot_time(&self, index: u32) -> f32 {
        if self.clip_size == 0 {
            return index as f32 / self.fire_rate;
        }
        let cycle = (self.clip_size.saturating_sub(1) as f32) / self.fire_rate + self.reload_time;
        let c = index / self.clip_size;
        let m = index % self.clip_size;
        c as f32 * cycle + m as f32 / self.fire_rate
    }
}

/// Before/after impact on the player's equipped weapon (from armor, chems, magazines, SPECIAL buffs).
#[derive(Clone, Debug, PartialEq)]
pub struct WeaponImpact {
    pub before: WeaponCalc,
    pub after: WeaponCalc,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WeaponView {
    pub name: String,
    pub candidate: WeaponCalc,
    pub equipped: Option<WeaponCalc>,
    pub ammo_name: Option<String>,
    pub ammo_carried: i32,
    pub weight: f32,
    pub base_value: i32,
    pub condition: f32,
    pub str_req: u32,
    pub skill_name: String,
    pub skill_req: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BonusRow {
    pub label: String,
    pub before: f32,
    pub after: f32,
    pub suffix: &'static str,
    pub higher_is_better: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SkillGate {
    pub skill_name: String,
    pub threshold: i32,
    pub before: i32,
    pub after: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ArmorView {
    pub name: String,
    pub armor_type: String,
    pub old_name: Option<String>,
    pub is_headwear: bool,
    pub total_dt_before: f32,
    pub total_dt_after: f32,
    pub slot_weight_before: f32,
    pub slot_weight_after: f32,
    pub base_value: i32,
    pub condition: f32,
    pub has_dt_plot: bool,
    pub bonuses: Vec<BonusRow>,
    pub skill_gates: Vec<SkillGate>,
    pub with_weapon: Option<WeaponImpact>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ConsumableKind {
    /// Weapon damage chem (e.g. Psycho, Slasher): trimmed Master Panel + 10s damage graph + any extra stat rows (e.g. Slasher +25 DR).
    DamageChem {
        weapon_name: String,
        normal_bonus_pct: i32,
        before: WeaponCalc,
        after: WeaponCalc,
        extra_rows: Vec<BonusRow>,
    },
    /// Weapon crit chem/magazine (e.g. True Police Stories): trimmed Master Panel + 10s damage graph.
    CritChem {
        weapon_name: String,
        before: WeaponCalc,
        after: WeaponCalc,
        extra_rows: Vec<BonusRow>,
    },
    /// Accuracy chem (e.g. Steady): both Hip fire & Aiming spreads + side-by-side accuracy circles.
    AccuracyChem {
        weapon_name: String,
        hip_spread_before: f32,
        hip_spread_after: f32,
        hip_cm_before: i32,
        hip_cm_after: i32,
        aim_spread_before: f32,
        aim_spread_after: f32,
        aim_cm_before: i32,
        aim_cm_after: i32,
    },
    /// Healing aid (e.g. Stimpak, food/drink): segmented HP bar + overheal + optional side effects (e.g. Rads).
    Healing {
        hp_before: i32,
        hp_after: i32,
        hp_max: i32,
        heal_amount: i32,
        side_effects: Vec<BonusRow>,
    },
    /// Attribute / capacity / skill chem (e.g. Buffout, Mentats, alcohol, magazines):
    /// changed stat rows + derived Max HP / Carry weight bars + optional cascaded equipped-weapon impact!
    Attributes {
        rows: Vec<BonusRow>,
        bars: Vec<(String, f32, f32, f32)>,
        weapon_impact: Option<WeaponImpact>,
    },
    /// Fallback for other aid / skill books / food.
    Generic {
        effects: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConsumableView {
    pub name: String,
    pub kind: ConsumableKind,
    pub duration: String,
    pub addiction_risk: Option<i32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CraftIngredient {
    pub name: String,
    pub owned: i32,
    pub needed: i32,
    pub is_target: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CraftView {
    pub name: String,
    pub recipe_name: String,
    pub skill_name: Option<String>,
    pub skill_have: i32,
    pub skill_need: i32,
    pub can_craft_after: bool,
    pub ingredients: Vec<CraftIngredient>,
    pub in_inventory: i32,
    pub weight: f32,
    pub base_value: i32,
    pub carried_weight: f32,
    pub max_weight: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MiscView {
    pub name: String,
    pub in_inventory: i32,
    pub weight: f32,
    pub base_value: i32,
    pub carried_weight: f32,
    pub max_weight: f32,
    pub ammo_effects: Vec<String>,
    pub hidden_on_hover: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum QuickViewModel {
    Weapon(WeaponView),
    Armor(ArmorView),
    Consumable(ConsumableView),
    Craft(CraftView),
    Misc(MiscView),
}

impl QuickViewModel {
    /// Whether Hover should stay hidden (e.g. Pre-war Money when Quick Loot already shows its value).
    pub fn hidden_on_hover(&self) -> bool {
        matches!(self, Self::Misc(m) if m.hidden_on_hover)
    }

    /// Whether this item uses the unified wide 2-column Master Panel Inspect frame.
    pub fn is_wide_inspect(&self) -> bool {
        matches!(
            self,
            Self::Weapon(_)
                | Self::Armor(_)
                | Self::Consumable(ConsumableView {
                    kind: ConsumableKind::DamageChem { .. }
                        | ConsumableKind::CritChem { .. }
                        | ConsumableKind::AccuracyChem { .. }
                        | ConsumableKind::Healing { .. }
                        | ConsumableKind::Attributes { .. },
                    ..
                })
        )
    }
}

fn format_duration(seconds: u32) -> String {
    if seconds == 0 {
        "Instant".into()
    } else if seconds >= 120 && seconds.is_multiple_of(60) {
        format!("{} min", seconds / 60)
    } else {
        format!("{seconds} s")
    }
}

fn weapon_skill_code(w: &WeaponStats) -> Option<u16> {
    w.skill.as_deref().and_then(fnv_game::functions::av_by_name)
}

fn skill_av(w: &WeaponStats, script: Option<&mut crate::script::ScriptState>, sim: &mut SimState) -> f32 {
    let default_skill = fnv_combat::damage::Attacker::default().skill;
    weapon_skill_code(w)
        .map_or(default_skill, |code| {
            crate::combat::actor_av(script, sim, FormId::PLAYER_REF, code).unwrap_or(default_skill)
        })
}

/// Snapshot of player combat inputs used to simulate before/after weapon performance when
/// SPECIALs, skills, crit chance, or damage multipliers change.
#[derive(Clone, Copy, Debug)]
struct StatDelta {
    d_str: f32,
    d_per: f32,
    d_end: f32,
    d_cha: f32,
    d_int: f32,
    d_agl: f32,
    d_lck: f32,
    d_crit: f32,
    d_melee_dmg: f32,
    d_unarmed_dmg: f32,
    normal_mult: f32,
}

impl Default for StatDelta {
    fn default() -> Self {
        Self {
            d_str: 0.0,
            d_per: 0.0,
            d_end: 0.0,
            d_cha: 0.0,
            d_int: 0.0,
            d_agl: 0.0,
            d_lck: 0.0,
            d_crit: 0.0,
            d_melee_dmg: 0.0,
            d_unarmed_dmg: 0.0,
            normal_mult: 1.0,
        }
    }
}

impl StatDelta {
    fn special_delta(&self, code: u16) -> f32 {
        use fnv_game::actor_values::*;
        match code {
            STRENGTH => self.d_str,
            PERCEPTION => self.d_per,
            ENDURANCE => self.d_end,
            CHARISMA => self.d_cha,
            INTELLIGENCE => self.d_int,
            AGILITY => self.d_agl,
            LUCK => self.d_lck,
            _ => 0.0,
        }
    }

    fn record_av(&mut self, code: u16, amt: f32) {
        use fnv_game::actor_values::*;
        match code {
            STRENGTH => self.d_str += amt,
            PERCEPTION => self.d_per += amt,
            ENDURANCE => self.d_end += amt,
            CHARISMA => self.d_cha += amt,
            INTELLIGENCE => self.d_int += amt,
            AGILITY => self.d_agl += amt,
            LUCK => self.d_lck += amt,
            CRITICAL_CHANCE => self.d_crit += amt,
            MELEE_DAMAGE => self.d_melee_dmg += amt,
            UNARMED_DAMAGE => self.d_unarmed_dmg += amt,
            _ => {}
        }
    }
}

/// Compute `WeaponImpact` for the player's currently equipped weapon when `changes` (raw AV deltas
/// plus `StatDelta`) are applied. Returns `None` if no weapon is equipped or no displayed combat
/// stat actually changes.
#[allow(clippy::too_many_arguments)]
fn simulate_equipped_weapon_impact(
    combat: &crate::combat::Combat,
    sim: &mut SimState,
    mut script: Option<&mut crate::script::ScriptState>,
    base_crit: f32,
    strength: f32,
    delta: StatDelta,
    raw_changes: &[(u16, f32)],
) -> Option<WeaponImpact> {
    let (wid, w, before) =
        equipped_weapon_calc(combat, sim, script.as_deref_mut(), base_crit, strength)?;
    let skill_code = weapon_skill_code(&w);
    let cur_skill = skill_av(&w, script.as_deref_mut(), sim);
    let cur_luck = crate::combat::actor_av(script.as_deref_mut(), sim, FormId::PLAYER_REF, fnv_game::actor_values::LUCK).unwrap_or(5.0);

    // Direct skill delta + governing SPECIAL (+2/pt) + Luck (+0.5/pt, ceiling)
    let mut d_skill = 0.0f32;
    if let Some(sc) = skill_code {
        for &(code, amt) in raw_changes {
            if code == sc {
                d_skill += amt;
            }
        }
        if let Some(gov) = governing_special(sc) {
            let cur_gov = crate::combat::actor_av(script.as_deref_mut(), sim, FormId::PLAYER_REF, gov).unwrap_or(5.0);
            let after_gov = (cur_gov + delta.special_delta(gov)).clamp(1.0, 10.0);
            d_skill += 2.0 * (after_gov - cur_gov);
        }
    }
    let after_luck = (cur_luck + delta.d_lck).clamp(1.0, 10.0);
    d_skill += (after_luck * 0.5).ceil() - (cur_luck * 0.5).ceil();

    let after_skill = (cur_skill + d_skill).clamp(0.0, 100.0);
    let after_str = (strength + delta.d_str).clamp(1.0, 10.0);
    let after_crit = base_crit + delta.d_crit + combat.rules.crit_luck_mult * (after_luck - cur_luck);

    let perks = crate::combat::card_perks(script, sim, wid);
    let inv = sim.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref());
    let cond = inv.and_then(|i| i.condition_in_use(wid)).unwrap_or(1.0);
    let after = WeaponCalc::compute_with_bonuses(
        before.name.clone(),
        &w,
        &combat.rules,
        cond,
        after_skill,
        after_str,
        after_crit,
        &perks,
        delta.normal_mult,
        delta.d_melee_dmg,
        delta.d_unarmed_dmg,
    );
    if weapon_calc_changed(&before, &after) {
        Some(WeaponImpact { before, after })
    } else {
        None
    }
}

fn equipped_weapon_calc(
    combat: &crate::combat::Combat,
    sim: &mut SimState,
    mut script: Option<&mut crate::script::ScriptState>,
    base_crit: f32,
    strength: f32,
) -> Option<(FormId, WeaponStats, WeaponCalc)> {
    let worn = sim.world.equipment(FormId::PLAYER_REF).unwrap_or_default();
    let held = worn
        .into_iter()
        .find(|&e| sim.forms.item(e).is_some_and(|it| it.kind == ItemKind::Weapon))?;
    let raw = combat.forms.weapons.get(&held)?;
    let inv = sim.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref());
    let cond = inv.and_then(|i| i.condition_in_use(held)).unwrap_or(1.0);
    let mods = inv.map_or(0, |i| i.mods_in_use(held));
    let w = raw.modded(mods);
    if w.base_damage <= 0 {
        return None;
    }
    let name = sim
        .forms
        .bases
        .get(&held)
        .and_then(|b| b.name.clone())
        .or_else(|| w.name.clone())
        .unwrap_or_else(|| "Weapon".into());
    let skill = skill_av(&w, script.as_deref_mut(), sim);
    let perks = crate::combat::card_perks(script, sim, held);
    let calc = WeaponCalc::compute(name, &w, &combat.rules, cond, skill, strength, base_crit, &perks, 1.0);
    Some((held, w, calc))
}

fn player_carried_and_max(sim: &mut SimState, script: Option<&mut crate::script::ScriptState>) -> (f32, f32) {
    let carried = sim.world.carried_weight(FormId::PLAYER_REF).unwrap_or(0.0) as f32;
    let max_wt = crate::combat::actor_av(script, sim, FormId::PLAYER_REF, fnv_game::actor_values::CARRY_WEIGHT).unwrap_or(200.0);
    (carried, max_wt.max(1.0))
}

/// Build the rich [`QuickViewModel`] for a hovered Quick Loot row or loose world item [design].
#[allow(clippy::too_many_arguments)]
pub fn build_quick_view(
    row: &Row,
    is_world: bool,
    ql_shows_wg_val: bool,
    combat: Option<&crate::combat::Combat>,
    sim: &mut SimState,
    forms: Option<&mut crate::pipboy::stats::read::Forms>,
    mut script: Option<&mut crate::script::ScriptState>,
) -> Option<QuickViewModel> {
    let rules = combat.map(|c| &c.rules);
    let base_crit = crate::combat::actor_av(script.as_deref_mut(), sim, FormId::PLAYER_REF, fnv_game::actor_values::CRITICAL_CHANCE)
        .unwrap_or_else(|| {
            let d = fnv_combat::damage::Attacker::default();
            rules.map_or(5.0, |r| r.crit_luck_base + r.crit_luck_mult * d.luck)
        });
    let strength = crate::combat::actor_av(script.as_deref_mut(), sim, FormId::PLAYER_REF, fnv_game::actor_values::STRENGTH).unwrap_or(5.0);

    match row.kind {
        Some(ItemKind::Weapon) => {
            let c = combat?;
            let w = c.forms.weapons.get(&row.item)?.modded(row.mods);
            if w.base_damage <= 0 {
                return None;
            }
            let cond = row.condition.unwrap_or(1.0);
            let skill = skill_av(&w, script.as_deref_mut(), sim);
            let perks = crate::combat::card_perks(script.as_deref_mut(), sim, row.item);
            let candidate = WeaponCalc::compute(row.name.clone(), &w, &c.rules, cond, skill, strength, base_crit, &perks, 1.0);
            // Compare against the player's currently equipped weapon even if it has the same FormID
            // (e.g. a fresh 100% Varmint Rifle on a table vs your worn 40% Varmint Rifle).
            let equipped = equipped_weapon_calc(c, sim, script, base_crit, strength).map(|(_, _, calc)| calc);
            let choices = c.forms.ammo_choices(&w);
            let (ammo_name, ammo_carried) = choices
                .iter()
                .map(|&a| (a, sim.world.item_count(FormId::PLAYER_REF, a).unwrap_or(0)))
                .max_by_key(|&(_, count)| count)
                .map_or((None, 0), |(a, count)| {
                    let label = c.forms.ammo.get(&a).and_then(|am| am.short_name.clone().or_else(|| am.name.clone()));
                    (label, count)
                });
            let skill_name = w.skill.clone().unwrap_or_else(|| "Guns".into());
            Some(QuickViewModel::Weapon(WeaponView {
                name: row.name.clone(),
                candidate,
                equipped,
                ammo_name,
                ammo_carried,
                weight: row.weight.unwrap_or(w.weight),
                base_value: row.value.unwrap_or(w.value),
                condition: cond,
                str_req: w.strength_req,
                skill_name,
                skill_req: w.skill_req,
            }))
        }
        Some(ItemKind::Armor) => {
            let c = combat?;
            let a = c.forms.armor.get(&row.item)?;
            let penalty = script
                .as_ref()
                .and_then(|s| s.rt.as_ref())
                .map_or(fnv_combat::condition::ARMOR_CONDITION_PENALTY, |rt| rt.game.armor_condition_penalty() as f32);
            let cond = row.condition.unwrap_or(1.0);
            let cand_dt = card_dt(a, cond, penalty);
            let worn = sim.world.equipment(FormId::PLAYER_REF).unwrap_or_default();
            let inv = sim.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref());
            let mut total_dt_before = 0.0f32;
            let mut replaced_dt = 0.0f32;
            let mut replaced_wt = 0.0f32;
            let mut old_name = None;
            for &e in &worn {
                if let Some(oa) = c.forms.armor.get(&e) {
                    let oc = inv.and_then(|i| i.condition_in_use(e)).unwrap_or(1.0);
                    let odt = card_dt(oa, oc, penalty);
                    total_dt_before += odt;
                    // Replace any currently worn piece occupying the same slot, including another
                    // copy of the same FormID (e.g. 100% Combat Armor vs worn 40% Combat Armor).
                    if a.slots != 0 && (oa.slots & a.slots) != 0 {
                        replaced_dt += odt;
                        replaced_wt += sim.forms.item(e).and_then(|it| it.weight).unwrap_or(0.0);
                        if old_name.is_none() {
                            old_name = sim.forms.bases.get(&e).and_then(|b| b.name.clone());
                        }
                    }
                }
            }
            let total_dt_after = (total_dt_before - replaced_dt + cand_dt).max(0.0);
            let is_headwear = (a.slots & fnv_combat::data::ArmorStats::UPPER_BODY) == 0 && a.slots != 0;
            let armor_type = if is_headwear {
                "Headwear".into()
            } else {
                sim.forms
                    .item(row.item)
                    .map(|it| crate::pipboy::labels::armour_class(it.armor_class).to_string())
                    .unwrap_or_else(|| "Apparel".into())
            };
            // Collect enchantment bonuses (e.g. +5 Repair, +1 Perception, +5 Crit Chance, +1 Luck, +2 STR)
            let mut bonuses = Vec::new();
            let mut skill_gates = Vec::new();
            let mut stat_delta = StatDelta::default();
            let mut raw_changes = Vec::new();
            if let Some(forms) = forms {
                let game = script.as_ref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
                if let Some(ench_id) = forms.live_item_ench(game, row.item.0) {
                    let ench = forms.live_ench(game, ench_id);
                    for &(code, amt_raw, detrimental) in &ench.changes {
                        let amt = if detrimental { -(amt_raw as f32) } else { amt_raw as f32 };
                        if amt.abs() < 0.01 {
                            continue;
                        }
                        stat_delta.record_av(code, amt);
                        raw_changes.push((code, amt));
                        if code != fnv_game::actor_values::CRITICAL_CHANCE {
                            let cur = crate::combat::actor_av(script.as_deref_mut(), sim, FormId::PLAYER_REF, code).unwrap_or(0.0);
                            let label = forms.short_name(code);
                            bonuses.push(BonusRow {
                                label: label.clone(),
                                before: cur,
                                after: cur + amt,
                                suffix: "",
                                higher_is_better: higher_is_better_av(code),
                            });
                            if (32..=45).contains(&code) && amt > 0.0 {
                                let b = cur.round() as i32;
                                let a_val = (cur + amt).round() as i32;
                                let threshold = [25, 50, 75, 100].into_iter().find(|&t| b < t).unwrap_or(100);
                                skill_gates.push(SkillGate { skill_name: label, threshold, before: b, after: a_val });
                            }
                        }
                    }
                }
            }
            // Derived Carry weight from +STR on Power Armor / gear
            if stat_delta.d_str.abs() >= 0.5 && !raw_changes.iter().any(|(c, _)| *c == fnv_game::actor_values::CARRY_WEIGHT) {
                let after_str = (strength + stat_delta.d_str).clamp(1.0, 10.0);
                let d_cw = 10.0 * (after_str - strength);
                if d_cw.abs() >= 0.5 {
                    let (_, cur_max) = player_carried_and_max(sim, script.as_deref_mut());
                    bonuses.push(BonusRow {
                        label: "Carry weight".into(),
                        before: cur_max,
                        after: cur_max + d_cw,
                        suffix: "",
                        higher_is_better: true,
                    });
                }
            }
            let with_weapon = simulate_equipped_weapon_impact(
                c,
                sim,
                script.as_deref_mut(),
                base_crit,
                strength,
                stat_delta,
                &raw_changes,
            );
            let has_dt_plot = (total_dt_after - total_dt_before).abs() >= 0.05;
            Some(QuickViewModel::Armor(ArmorView {
                name: row.name.clone(),
                armor_type,
                old_name,
                is_headwear,
                total_dt_before,
                total_dt_after,
                slot_weight_before: replaced_wt,
                slot_weight_after: row.weight.unwrap_or(0.0),
                base_value: row.value.unwrap_or(0),
                condition: cond,
                has_dt_plot,
                bonuses,
                skill_gates,
                with_weapon,
            }))
        }
        Some(ItemKind::Aid) => {
            build_consumable(row, combat, sim, forms, script, base_crit, strength)
        }
        _ => {
            build_craft_or_misc(row, is_world, ql_shows_wg_val, combat, sim, script)
        }
    }
}

fn build_consumable(
    row: &Row,
    combat: Option<&crate::combat::Combat>,
    sim: &mut SimState,
    forms: Option<&mut crate::pipboy::stats::read::Forms>,
    mut script: Option<&mut crate::script::ScriptState>,
    base_crit: f32,
    strength: f32,
) -> Option<QuickViewModel> {
    let (lines, named, duration_secs, addiction_risk) = if let Some(rt) = script.as_mut().and_then(|s| s.rt.as_mut()) {
        crate::script::with_world(rt, sim, |rt| {
            let lines = rt.game.aid_preview(FormId::PLAYER_REF, row.item);
            let named = rt.game.aid_preview_names(FormId::PLAYER_REF, row.item);
            let def = rt.game.ingestible_def(row.item).unwrap_or_default();
            let dur_mult = if matches!(def.equip_type, fnv_game::aid::EQUIP_CHEMS | fnv_game::aid::EQUIP_STIMPAK) {
                rt.game.entry_point(FormId::PLAYER_REF, fnv_game::perks::MODIFY_POSITIVE_CHEM_DURATION, 1.0).0
            } else {
                1.0
            };
            let raw_dur = rt
                .game
                .effect_list(row.item)
                .iter()
                .filter(|e| e.effect != fnv_game::aid::USAGE_MONITOR)
                .map(|e| e.duration)
                .max()
                .unwrap_or(0);
            let max_dur = (raw_dur as f64 * dur_mult).round().max(0.0) as u32;
            let risk = if def.withdrawal.is_none() || def.addiction_chance == 0.0 {
                None
            } else {
                let has_mon = rt.game.effect_list(row.item).iter().any(|e| e.effect == fnv_game::aid::USAGE_MONITOR);
                let usage = has_mon.then(|| rt.game.spell_usage(FormId::PLAYER_REF, row.item));
                let thresh = rt.game.world.setting_f32("fAddictionUsageMonitorThreshold").map_or(70.0, f64::from);
                let ch = fnv_game::aid::addiction_chance(&def, usage, thresh);
                Some((ch * 100.0).round() as i32)
            };
            (lines, named, max_dur, risk)
        })
    } else {
        (Vec::new(), Vec::new(), 0, None)
    };

    let duration = format_duration(duration_secs);
    let mut forms = forms;
    let effect_names: Vec<String> = forms
        .as_deref_mut()
        .map(|f| named.iter().map(|m| f.text(m.0).name.clone()).collect())
        .unwrap_or_default();

    let damage_bonus_pct: Option<i32> = effect_names.iter().find_map(|n| {
        let low = n.to_ascii_lowercase();
        if low.contains("damage") && low.contains('%') {
            let digits: String = low.chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit()).collect();
            digits.parse::<i32>().ok().filter(|&p| p > 0)
        } else {
            None
        }
    });
    let is_accuracy_chem = effect_names.iter().any(|n| {
        let low = n.to_ascii_lowercase();
        low.contains("steady") || low.contains("spread") || low.contains("accuracy")
    }) || row.name.eq_ignore_ascii_case("steady");

    // Collect all actor-value deltas and build a unified StatDelta for cascading
    let mut stat_delta = StatDelta::default();
    if let Some(pct) = damage_bonus_pct {
        stat_delta.normal_mult = 1.0 + (pct as f32) / 100.0;
    }
    let raw_changes: Vec<(u16, f32)> = lines
        .iter()
        .filter(|(_, a)| a.abs() >= 0.5)
        .map(|&(c, a)| {
            stat_delta.record_av(c, a as f32);
            (c, a as f32)
        })
        .collect();

    // Helper to build BonusRows for any non-crit AV changes (preserving secondary effects like Slasher's +25 DR!)
    let mut build_extra_rows = |skip_health: bool, skip_crit: bool, sim: &mut SimState, script: &mut Option<&mut crate::script::ScriptState>| -> Vec<BonusRow> {
        let mut out = Vec::new();
        for &(code, amt) in &raw_changes {
            if skip_health && code == fnv_game::actor_values::HEALTH {
                continue;
            }
            if skip_crit && code == fnv_game::actor_values::CRITICAL_CHANCE {
                continue;
            }
            let cur = crate::combat::actor_av(script.as_deref_mut(), sim, FormId::PLAYER_REF, code).unwrap_or(0.0);
            let label = if code == fnv_game::item_text::ALL_LIMBS {
                fnv_game::item_text::ALL_LIMBS_LABEL.into()
            } else if let Some(f) = forms.as_deref_mut() {
                f.short_name(code)
            } else {
                format!("AV {code}")
            };
            out.push(BonusRow {
                label,
                before: cur,
                after: cur + amt,
                suffix: "",
                higher_is_better: higher_is_better_av(code),
            });
        }
        out
    };

    // 1. Weapon damage-boosting chem/food (Psycho, Slasher, Yao Guai Meat, etc.)
    if let Some(pct) = damage_bonus_pct {
        if let Some(c) = combat {
            if let Some(impact) = simulate_equipped_weapon_impact(
                c,
                sim,
                script.as_deref_mut(),
                base_crit,
                strength,
                stat_delta,
                &raw_changes,
            ) {
                let extra_rows = build_extra_rows(false, true, sim, &mut script);
                return Some(QuickViewModel::Consumable(ConsumableView {
                    name: row.name.clone(),
                    kind: ConsumableKind::DamageChem {
                        weapon_name: impact.before.name.clone(),
                        normal_bonus_pct: pct,
                        before: impact.before,
                        after: impact.after,
                        extra_rows,
                    },
                    duration,
                    addiction_risk,
                }));
            }
        }
    }

    // 2. Direct crit chem / magazine (True Police Stories, etc.) with equipped weapon
    if stat_delta.d_crit >= 0.5 {
        if let Some(c) = combat {
            if let Some(impact) = simulate_equipped_weapon_impact(
                c,
                sim,
                script.as_deref_mut(),
                base_crit,
                strength,
                stat_delta,
                &raw_changes,
            ) {
                let extra_rows = build_extra_rows(false, true, sim, &mut script);
                return Some(QuickViewModel::Consumable(ConsumableView {
                    name: row.name.clone(),
                    kind: ConsumableKind::CritChem {
                        weapon_name: impact.before.name.clone(),
                        before: impact.before,
                        after: impact.after,
                        extra_rows,
                    },
                    duration,
                    addiction_risk,
                }));
            }
        }
    }

    // 3. Accuracy chem (Steady, etc.) with equipped gun — both Hip fire and Aiming
    if is_accuracy_chem {
        if let Some(c) = combat {
            if let Some((_, w, before)) = equipped_weapon_calc(c, sim, script.as_deref_mut(), base_crit, strength) {
                if before.kind == AttackKind::Gun {
                    let hip_before = before.hip_spread_deg.max(0.01);
                    let aim_before = before.aim_spread_deg.max(0.01);
                    let after = deviation_deg(0.0, w.min_spread.max(0.0)).max(0.01);
                    return Some(QuickViewModel::Consumable(ConsumableView {
                        name: row.name.clone(),
                        kind: ConsumableKind::AccuracyChem {
                            weapon_name: before.name,
                            hip_spread_before: hip_before,
                            hip_spread_after: after,
                            hip_cm_before: group_cm_at_25m(hip_before),
                            hip_cm_after: group_cm_at_25m(after),
                            aim_spread_before: aim_before,
                            aim_spread_after: after,
                            aim_cm_before: group_cm_at_25m(aim_before),
                            aim_cm_after: group_cm_at_25m(after),
                        },
                        duration,
                        addiction_risk,
                    }));
                }
            }
        }
    }

    // 4. Healing aid (Stimpak, food/drink restoring HP — even if it also adds Rads/Needs!)
    // Exclude Buffout-style temporary Max HP boosts that also boost SPECIALs (STR/END).
    let hp_gain: f64 = lines
        .iter()
        .filter(|(c, a)| *c == fnv_game::actor_values::HEALTH && *a > 0.0)
        .map(|(_, a)| *a)
        .sum();
    let has_special_buff = raw_changes.iter().any(|(c, _)| fnv_game::actor_values::SPECIALS.contains(c));
    if hp_gain >= 1.0 && !has_special_buff {
        let hp_cur = crate::combat::actor_av(script.as_deref_mut(), sim, FormId::PLAYER_REF, fnv_game::actor_values::HEALTH).unwrap_or(100.0);
        let hp_max = script
            .as_ref()
            .and_then(|s| s.rt.as_ref())
            .map(|rt| rt.game.max_health(FormId::PLAYER_REF) as f32)
            .unwrap_or(hp_cur.max(200.0));
        let heal = hp_gain.round() as i32;
        let before_i = hp_cur.round() as i32;
        let max_i = hp_max.round().max(1.0) as i32;
        let after_i = (before_i + heal).min(max_i);
        let side_effects = build_extra_rows(true, false, sim, &mut script);
        return Some(QuickViewModel::Consumable(ConsumableView {
            name: row.name.clone(),
            kind: ConsumableKind::Healing {
                hp_before: before_i,
                hp_after: after_i,
                hp_max: max_i,
                heal_amount: heal,
                side_effects,
            },
            duration,
            addiction_risk,
        }));
    }

    // 5. Attribute / capacity / skill chem (Buffout, Mentats, alcohol, magazines)
    // Cascades SPECIAL changes into derived Carry weight, Max HP, AP, and equipped weapon impact!
    if forms.is_some() {
        let mut attr_rows = Vec::new();
        let mut bars = Vec::new();
        let mut direct_hp_bonus = 0.0f32;
        let mut has_direct_cw = false;
        let mut has_direct_ap = false;

        for &(code, amt) in &raw_changes {
            if code == fnv_game::actor_values::HEALTH && duration_secs > 0 {
                direct_hp_bonus += amt;
                continue;
            }
            if code == fnv_game::actor_values::CARRY_WEIGHT {
                has_direct_cw = true;
            }
            if code == fnv_game::actor_values::ACTION_POINTS {
                has_direct_ap = true;
            }
            let cur = crate::combat::actor_av(script.as_deref_mut(), sim, FormId::PLAYER_REF, code).unwrap_or(0.0);
            let label = if code == fnv_game::item_text::ALL_LIMBS {
                fnv_game::item_text::ALL_LIMBS_LABEL.into()
            } else {
                forms.as_deref_mut().unwrap().short_name(code)
            };
            let after = cur + amt;
            attr_rows.push(BonusRow {
                label: label.clone(),
                before: cur,
                after,
                suffix: "",
                higher_is_better: higher_is_better_av(code),
            });
            if code == fnv_game::actor_values::CARRY_WEIGHT {
                bars.push((label, cur.max(0.0), after.max(0.0), cur.max(after).max(1.0)));
            }
        }

        // Derived Max HP (from +END * 20 + direct temporary HEALTH boost like Buffout's +60)
        let cur_end = crate::combat::actor_av(script.as_deref_mut(), sim, FormId::PLAYER_REF, fnv_game::actor_values::ENDURANCE).unwrap_or(5.0);
        let after_end = (cur_end + stat_delta.d_end).clamp(1.0, 10.0);
        let d_max_hp = direct_hp_bonus + 20.0 * (after_end - cur_end);
        if d_max_hp.abs() >= 0.5 {
            let cur_max_hp = script
                .as_ref()
                .and_then(|s| s.rt.as_ref())
                .map(|rt| rt.game.max_health(FormId::PLAYER_REF) as f32)
                .unwrap_or(200.0);
            let after_max_hp = (cur_max_hp + d_max_hp).max(1.0);
            attr_rows.push(BonusRow {
                label: "Max HP".into(),
                before: cur_max_hp,
                after: after_max_hp,
                suffix: "",
                higher_is_better: true,
            });
            bars.push(("Max HP".into(), cur_max_hp, after_max_hp, cur_max_hp.max(after_max_hp)));
        }

        // Derived Carry weight (from +STR * 10, unless directly present)
        if !has_direct_cw && stat_delta.d_str.abs() >= 0.5 {
            let after_str = (strength + stat_delta.d_str).clamp(1.0, 10.0);
            let d_cw = 10.0 * (after_str - strength);
            if d_cw.abs() >= 0.5 {
                let (_, cur_cw) = player_carried_and_max(sim, script.as_deref_mut());
                let after_cw = (cur_cw + d_cw).max(1.0);
                attr_rows.push(BonusRow {
                    label: "Carry weight".into(),
                    before: cur_cw,
                    after: after_cw,
                    suffix: "",
                    higher_is_better: true,
                });
                bars.push(("Carry weight".into(), cur_cw, after_cw, cur_cw.max(after_cw)));
            }
        }

        // Derived Action Points (from +AGL * 3, unless directly present)
        if !has_direct_ap && stat_delta.d_agl.abs() >= 0.5 {
            let cur_agl = crate::combat::actor_av(script.as_deref_mut(), sim, FormId::PLAYER_REF, fnv_game::actor_values::AGILITY).unwrap_or(5.0);
            let after_agl = (cur_agl + stat_delta.d_agl).clamp(1.0, 10.0);
            let d_ap = 3.0 * (after_agl - cur_agl);
            if d_ap.abs() >= 0.5 {
                let cur_ap = crate::combat::actor_av(script.as_deref_mut(), sim, FormId::PLAYER_REF, fnv_game::actor_values::ACTION_POINTS).unwrap_or(80.0);
                attr_rows.push(BonusRow {
                    label: "Action Points".into(),
                    before: cur_ap,
                    after: cur_ap + d_ap,
                    suffix: "",
                    higher_is_better: true,
                });
            }
        }

        // Cascaded equipped-weapon impact (e.g. Buffout + Melee weapon, Alcohol + Melee, Guns & Bullets, Luck chems!)
        let weapon_impact = combat.and_then(|c| {
            simulate_equipped_weapon_impact(
                c,
                sim,
                script,
                base_crit,
                strength,
                stat_delta,
                &raw_changes,
            )
        });

        if !attr_rows.is_empty() && (named.is_empty() || weapon_impact.is_some()) {
            return Some(QuickViewModel::Consumable(ConsumableView {
                name: row.name.clone(),
                kind: ConsumableKind::Attributes { rows: attr_rows, bars, weapon_impact },
                duration,
                addiction_risk,
            }));
        }
        let mut effs: Vec<String> = attr_rows
            .iter()
            .map(|r| format!("{} {:+.0}", r.label, r.after - r.before))
            .collect();
        if let Some(f) = forms {
            for m in named {
                let n = f.text(m.0).name.clone();
                if !n.is_empty() {
                    effs.push(n);
                }
            }
        }
        if !effs.is_empty() {
            return Some(QuickViewModel::Consumable(ConsumableView {
                name: row.name.clone(),
                kind: ConsumableKind::Generic { effects: effs },
                duration,
                addiction_risk,
            }));
        }
    }
    None
}

fn build_craft_or_misc(
    row: &Row,
    is_world: bool,
    ql_shows_wg_val: bool,
    combat: Option<&crate::combat::Combat>,
    sim: &mut SimState,
    mut script: Option<&mut crate::script::ScriptState>,
) -> Option<QuickViewModel> {
    let weight = row.weight.unwrap_or(0.0);
    let base_value = row.value.unwrap_or(0);
    let in_inventory = sim.world.item_count(FormId::PLAYER_REF, row.item).unwrap_or(0);
    let (carried_weight, max_weight) = player_carried_and_max(sim, script.as_deref_mut());

    // Special ammo: show ammo effects cleanly
    if row.kind == Some(ItemKind::Ammo) {
        let ammo_effects: Vec<String> = combat
            .and_then(|c| c.forms.ammo.get(&row.item))
            .into_iter()
            .flat_map(|a| &a.effects)
            .filter_map(|id| combat?.forms.ammo_effects.get(id))
            .filter_map(|e| {
                let val = match e.operation.as_deref()? {
                    "Multiply" => format!("x{:.2}", e.value),
                    "Add" => format!("{:+}", e.value),
                    "Subtract" => format!("{:+}", -e.value),
                    _ => return None,
                };
                let name = e.name.as_deref().filter(|n| !n.trim().is_empty()).unwrap_or("Ammo effect");
                Some(format!("{name} {val}"))
            })
            .collect();
        if !ammo_effects.is_empty() {
            return Some(QuickViewModel::Misc(MiscView {
                name: row.name.clone(),
                in_inventory,
                weight,
                base_value,
                carried_weight,
                max_weight,
                ammo_effects,
                hidden_on_hover: false,
            }));
        }
    }

    // Check if this item is an ingredient in a crafting recipe (prioritize completable -> 1 away)
    type PickedCraft = (u8, String, Option<(u16, String, i32)>, Vec<CraftIngredient>, u32);
    let picked_craft = if let Some(rt) = script.as_ref().and_then(|s| s.rt.as_ref()) {
        let mut best: Option<PickedCraft> = None;
        for r in rt.game.data.recipes.values() {
            if !r.ingredients.iter().any(|(id, c)| *id == row.item && *c > 0) {
                continue;
            }
            let mut missing_after = 0u32;
            let mut ingredients = Vec::new();
            for &(ing_id, raw_need) in &r.ingredients {
                let need = raw_need.max(0);
                if need == 0 {
                    continue;
                }
                let owned = sim.world.item_count(FormId::PLAYER_REF, ing_id).unwrap_or(0);
                let after = if ing_id == row.item { owned + 1 } else { owned };
                if after < need {
                    missing_after += 1;
                }
                let name = sim
                    .forms
                    .bases
                    .get(&ing_id)
                    .and_then(|b| b.name.clone())
                    .unwrap_or_else(|| format!("{:08X}", ing_id.0));
                ingredients.push(CraftIngredient {
                    name,
                    owned,
                    needed: need,
                    is_target: ing_id == row.item,
                });
            }
            let priority = if missing_after == 0 { 0 } else if missing_after == 1 { 1 } else { 2 };
            if best.as_ref().is_some_and(|(p, ..)| *p <= priority) {
                continue;
            }
            let skill = r.skill.map(|(code, req)| (code, fnv_game::chargen::skill_name(&rt.game, code), req as i32));
            best = Some((priority, r.name.clone(), skill, ingredients, missing_after));
            if priority == 0 {
                break;
            }
        }
        best
    } else {
        None
    };
    if let Some((_, recipe_name, skill, ingredients, missing_after)) = picked_craft {
        let (skill_name, skill_have, skill_need) = if let Some((code, sname, req)) = skill {
            let have = crate::combat::actor_av(script, sim, FormId::PLAYER_REF, code).unwrap_or(0.0).round() as i32;
            (Some(sname), have, req)
        } else {
            (None, 0, 0)
        };
        let can_craft_after = missing_after == 0 && (skill_name.is_none() || skill_have >= skill_need);
        return Some(QuickViewModel::Craft(CraftView {
            name: row.name.clone(),
            recipe_name,
            skill_name,
            skill_have,
            skill_need,
            can_craft_after,
            ingredients,
            in_inventory,
            weight,
            base_value,
            carried_weight,
            max_weight,
        }));
    }

    let is_caps = row.item == FormId(0x0000_000F);
    let is_trivial = is_caps
        || matches!(row.kind, Some(ItemKind::Key | ItemKind::Note))
        || (weight <= 0.0 && (base_value <= 1 || !is_world))
        || (is_world && weight <= 0.0)
        || (!is_world && ql_shows_wg_val && weight <= 0.0);

    Some(QuickViewModel::Misc(MiscView {
        name: row.name.clone(),
        in_inventory,
        weight,
        base_value,
        carried_weight,
        max_weight,
        ammo_effects: Vec::new(),
        hidden_on_hover: is_trivial || (is_world && weight > 0.0 && carried_weight + weight <= max_weight),
    }))
}
