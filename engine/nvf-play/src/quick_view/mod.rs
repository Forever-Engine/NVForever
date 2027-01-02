//! Floating item inspector for Quick View (Hover and Master Panel Inspect on `I`) [design].
//!
//! - [`model`]: Game-math extraction for weapons, armor, consumables, crafting ingredients, and loot.
//! - [`charts`]: Antialiased vector layers (damage-over-time graph, armor blocked-per-hit comparison,
//!   dual-stance Steady accuracy circles, segmented HUD bars).
//! - [`layout`]: Unified Hover and 2-column Master Panel Inspect layouts using Quick Loot's typography.

pub mod charts;
pub mod layout;
pub mod model;

pub use charts::VectorLayer;
pub use layout::layout_quick_view;
pub use model::{build_quick_view, QuickViewModel, ViewMode};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quick_loot::{overlaps, Fonts, Ink};
    use crate::quick_view::model::{
        higher_is_better_av, weapon_calc_changed, ArmorView, BonusRow, ConsumableKind,
        ConsumableView, CraftIngredient, CraftView, MiscView, WeaponCalc, WeaponImpact, WeaponView,
    };
    use crate::start_menu::Faces;
    use bevy::prelude::Handle;
    use fnv_combat::damage::{entry, EntryOps, PerkOp};
    use fnv_combat::data::WeaponStats;
    use fnv_combat::tuning::Rules;

    fn both_fonts() -> Vec<(&'static str, Fonts)> {
        let plain = Faces::plain();
        let mut out = vec![("Original", Fonts::raster(&plain))];
        if let Some(m) = crate::vector_font::metrics() {
            out.push(("Sharp", Fonts::sharp(&plain, m, Handle::default())));
        }
        out
    }

    fn assert_no_overlaps(name: &str, model: &QuickViewModel, mode: ViewMode, max_w: f32) {
        for (fname, fonts) in both_fonts() {
            let laid = layout_quick_view(model, mode, &fonts, max_w);
            let bad = overlaps(&laid, &fonts);
            assert!(bad.is_empty(), "{fname} {name} {mode:?} overlaps: {bad:?}");
        }
    }

    fn sample_weapon(name: &str, base: i32, mult: f32, crit: u32, rate: f32, cap: u32, reload: f32) -> WeaponCalc {
        let w = WeaponStats {
            base_damage: base,
            crit_mult: mult,
            crit_damage: crit,
            attack_shots_per_sec: rate,
            clip_size: cap,
            reload_time: reload,
            min_spread: 0.5,
            ..Default::default()
        };
        WeaponCalc::compute(name.into(), &w, &Rules::defaults(), 1.0, 100.0, 5.0, 15.0, &fnv_combat::damage::NoPerks, 1.0)
    }

    #[test]
    fn weapon_calc_matches_single_shot_and_milestone_math() {
        let pistol = sample_weapon("Silenced .22 Pistol", 9, 3.0, 18, 3.5, 16, 1.5);
        assert_eq!(pistol.crit_chance.round() as i32, 45);
        assert!(pistol.critical > pistol.normal);
        assert!(pistol.sneak > pistol.critical);
        assert!(pistol.burst_dps > pistol.sustained_dps);
        assert!(pistol.hip_spread_deg >= pistol.aim_spread_deg);
        assert!(pistol.damage_at(2.0) < pistol.damage_at(5.0));
        assert!(pistol.damage_at(5.0) < pistol.damage_at(10.0));
    }

    #[test]
    fn melee_unarmed_perks_and_thrown_weapons_are_accurate() {
        let rules = Rules::defaults();
        let sledge = WeaponStats {
            base_damage: 40,
            crit_mult: 1.0,
            crit_damage: 40,
            attack_shots_per_sec: 1.2,
            clip_size: 0,
            anim_type: Some("Melee (2 Hand)".into()),
            ..Default::default()
        };
        let str5 = WeaponCalc::compute("Super Sledge".into(), &sledge, &rules, 1.0, 50.0, 5.0, 5.0, &fnv_combat::damage::NoPerks, 1.0);
        let str7 = WeaponCalc::compute("Super Sledge".into(), &sledge, &rules, 1.0, 54.0, 7.0, 5.0, &fnv_combat::damage::NoPerks, 1.0);
        assert!(str7.normal > str5.normal, "Buffout +STR/+Melee skill must raise melee normal damage");
        assert!(weapon_calc_changed(&str5, &str7));
        // Melee sneak attacks use 5x multiplier (rules.sneak_mult_melee), not 2x!
        assert!((str5.sneak - (str5.normal * rules.sneak_mult_melee + str5.crit_bonus)).abs() < 0.01);
        assert_eq!(str5.hip_spread_deg, 0.0);
        assert_eq!(str5.aim_spread_deg, 0.0);

        // Crit chance & spread perks must apply
        let gun = WeaponStats { base_damage: 16, crit_mult: 1.0, crit_damage: 16, min_spread: 0.5, ..Default::default() };
        let plain = WeaponCalc::compute("9mm".into(), &gun, &rules, 1.0, 50.0, 5.0, 5.0, &fnv_combat::damage::NoPerks, 1.0);
        let perks = EntryOps(vec![
            (entry::CALCULATE_MY_CRITICAL_HIT_CHANCE, PerkOp::Add(5.0), "Finesse".into()),
            (entry::CALCULATE_GUN_SPREAD, PerkOp::Mul(0.8), "Trigger Discipline".into()),
        ]);
        let perked = WeaponCalc::compute("9mm".into(), &gun, &rules, 1.0, 50.0, 5.0, 5.0, &perks, 1.0);
        assert!((perked.crit_chance - (plain.crit_chance + 5.0)).abs() < 0.01);
        assert!(perked.hip_spread_deg < plain.hip_spread_deg);

        // Thrown grenades label Magazine as "Thrown", not "Melee"
        let grenade = WeaponStats {
            base_damage: 100,
            clip_size: 0,
            anim_type: Some("Hand to Hand Throw".into()),
            ..Default::default()
        };
        let gc = WeaponCalc::compute("Frag Grenade".into(), &grenade, &rules, 1.0, 50.0, 5.0, 5.0, &fnv_combat::damage::NoPerks, 1.0);
        assert!(gc.is_thrown);
        let fonts = both_fonts().into_iter().next().unwrap().1;
        let model = QuickViewModel::Weapon(WeaponView {
            name: "Frag Grenade".into(),
            candidate: gc,
            equipped: None,
            ammo_name: None,
            ammo_carried: 0,
            weight: 0.5,
            base_value: 50,
            condition: 1.0,
            str_req: 0,
            skill_name: "Explosives".into(),
            skill_req: 0,
        });
        let laid = layout_quick_view(&model, ViewMode::Inspect, &fonts, 800.0);
        let txt: String = laid.pieces.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join(" ");
        assert!(txt.contains("Thrown") && !txt.contains("Melee"), "Thrown explosive should say Thrown, got: {txt}");
    }

    #[test]
    fn weapon_layouts_cover_hover_and_master_inspect() {
        let fonts = both_fonts().into_iter().next().unwrap().1;
        let pistol = sample_weapon("Silenced .22 Pistol", 9, 3.0, 18, 3.5, 16, 1.5);
        let rifle = sample_weapon("Varmint Rifle", 18, 1.0, 18, 1.2158, 5, 2.25);
        let model = QuickViewModel::Weapon(WeaponView {
            name: "Silenced .22 Pistol".into(),
            candidate: pistol,
            equipped: Some(rifle),
            ammo_name: Some(".22LR".into()),
            ammo_carried: 0,
            weight: 3.0,
            base_value: 80,
            condition: 0.55,
            str_req: 1,
            skill_name: "Guns".into(),
            skill_req: 0,
        });
        assert_no_overlaps("weapon", &model, ViewMode::Hover, 400.0);
        assert_no_overlaps("weapon", &model, ViewMode::Inspect, 800.0);
        let hover = layout_quick_view(&model, ViewMode::Hover, &fonts, 400.0);
        let hover_text: String = hover.pieces.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join(" ");
        assert!(hover_text.contains("Normal") && hover_text.contains("Critical") && hover_text.contains("Sneak") && hover_text.contains("Crit chance"));

        let inspect = layout_quick_view(&model, ViewMode::Inspect, &fonts, 800.0);
        let inspect_text: String = inspect.pieces.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join(" ");
        assert!(inspect_text.contains("CRITICAL") && inspect_text.contains("Base") && inspect_text.contains("Multiplier") && inspect_text.contains("Damage"));
        assert!(inspect_text.contains("WEAPON") && inspect_text.contains("ITEM") && inspect_text.contains("Total damage"));
        assert!(!inspect.vectors.is_empty(), "Inspect should emit graph and condition bar vector layers");
    }

    #[test]
    fn armor_and_beret_descend_from_master_panel() {
        let fonts = both_fonts().into_iter().next().unwrap().1;
        let combat = QuickViewModel::Armor(ArmorView {
            name: "Combat Armor".into(),
            armor_type: "Medium".into(),
            old_name: Some("Leather Armor, Reinforced".into()),
            is_headwear: false,
            total_dt_before: 13.0,
            total_dt_after: 18.0,
            slot_weight_before: 15.0,
            slot_weight_after: 25.0,
            base_value: 6500,
            condition: 0.85,
            has_dt_plot: true,
            bonuses: Vec::new(),
            skill_gates: Vec::new(),
            with_weapon: None,
        });
        assert_no_overlaps("combat_armor", &combat, ViewMode::Hover, 400.0);
        assert_no_overlaps("combat_armor", &combat, ViewMode::Inspect, 800.0);
        let inspect = layout_quick_view(&combat, ViewMode::Inspect, &fonts, 800.0);
        let txt: String = inspect.pieces.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join(" ");
        assert!(txt.contains("Damage blocked per hit") && txt.contains("Better above") && txt.contains("Full benefit at") && txt.contains("ITEM"));
        assert!(inspect.vectors.len() >= 4);

        let pistol_before = sample_weapon("Silenced .22 Pistol", 9, 3.0, 18, 3.5, 16, 1.5);
        let mut pistol_after = pistol_before.clone();
        pistol_after.base_crit = 20.0;
        pistol_after.crit_chance = 60.0;
        pistol_after.burst_dps = 84.0;
        pistol_after.sustained_dps = 66.0;
        pistol_after.mag_damage = 384.0;

        let beret = QuickViewModel::Armor(ArmorView {
            name: "1st Recon Beret".into(),
            armor_type: "Headwear".into(),
            old_name: Some("Combat Helmet".into()),
            is_headwear: true,
            total_dt_before: 13.0,
            total_dt_after: 10.0,
            slot_weight_before: 3.0,
            slot_weight_after: 1.0,
            base_value: 40,
            condition: 1.0,
            has_dt_plot: true,
            bonuses: vec![BonusRow { label: "Perception".into(), before: 5.0, after: 6.0, suffix: "", higher_is_better: true }],
            skill_gates: Vec::new(),
            with_weapon: Some(WeaponImpact { before: pistol_before, after: pistol_after }),
        });
        assert_no_overlaps("beret", &beret, ViewMode::Hover, 400.0);
        assert_no_overlaps("beret", &beret, ViewMode::Inspect, 800.0);
        let beret_in = layout_quick_view(&beret, ViewMode::Inspect, &fonts, 800.0);
        let btxt: String = beret_in.pieces.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join(" ");
        assert!(btxt.contains("vs. Combat Helmet") && btxt.contains("CRITICAL") && btxt.contains("ITEM") && btxt.contains("Damage blocked per hit"));
        let crit_y = beret_in.pieces.iter().find(|p| p.text == "Crit chance").unwrap().base;
        let dt_y = beret_in.pieces.iter().find(|p| p.text == "Total DT").unwrap().base;
        assert!(crit_y < dt_y, "Beret should keep weapon outcomes above Total DT");
    }

    #[test]
    fn consumables_buffout_melee_rads_and_craft_lay_out_cleanly() {
        let fonts = both_fonts().into_iter().next().unwrap().1;
        let pistol = sample_weapon("Silenced .22 Pistol", 9, 3.0, 18, 3.5, 16, 1.5);
        let mut after_tps = pistol.clone();
        after_tps.base_crit = 20.0;
        after_tps.crit_chance = 60.0;
        after_tps.burst_dps = 84.0;
        after_tps.sustained_dps = 66.0;
        after_tps.mag_damage = 384.0;
        let tps = QuickViewModel::Consumable(ConsumableView {
            name: "True Police Stories".into(),
            kind: ConsumableKind::CritChem {
                weapon_name: "Silenced .22 Pistol".into(),
                before: pistol.clone(),
                after: after_tps,
                extra_rows: Vec::new(),
            },
            duration: "60 s".into(),
            addiction_risk: None,
        });
        assert_no_overlaps("tps", &tps, ViewMode::Hover, 400.0);
        assert_no_overlaps("tps", &tps, ViewMode::Inspect, 800.0);
        let tps_hover = layout_quick_view(&tps, ViewMode::Hover, &fonts, 400.0);
        let thtxt: String = tps_hover.pieces.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join(" ");
        assert!(!thtxt.contains("With Silenced"), "Consumable Hover should stay titleless");

        // Buffout + Melee weapon equipped: shows cascaded weapon damage/DPS ABOVE STR/END/Max HP/Carry weight
        let rules = Rules::defaults();
        let sledge = WeaponStats {
            base_damage: 40,
            crit_mult: 1.0,
            crit_damage: 40,
            attack_shots_per_sec: 1.2,
            clip_size: 0,
            anim_type: Some("Melee (2 Hand)".into()),
            ..Default::default()
        };
        let m_before = WeaponCalc::compute("Super Sledge".into(), &sledge, &rules, 1.0, 50.0, 5.0, 5.0, &fnv_combat::damage::NoPerks, 1.0);
        let m_after = WeaponCalc::compute("Super Sledge".into(), &sledge, &rules, 1.0, 54.0, 7.0, 5.0, &fnv_combat::damage::NoPerks, 1.0);
        let buffout = QuickViewModel::Consumable(ConsumableView {
            name: "Buffout".into(),
            kind: ConsumableKind::Attributes {
                rows: vec![
                    BonusRow { label: "Strength".into(), before: 5.0, after: 7.0, suffix: "", higher_is_better: true },
                    BonusRow { label: "Endurance".into(), before: 5.0, after: 8.0, suffix: "", higher_is_better: true },
                    BonusRow { label: "Max HP".into(), before: 200.0, after: 320.0, suffix: "", higher_is_better: true },
                    BonusRow { label: "Carry weight".into(), before: 200.0, after: 220.0, suffix: "", higher_is_better: true },
                ],
                bars: vec![
                    ("Max HP".into(), 200.0, 320.0, 320.0),
                    ("Carry weight".into(), 200.0, 220.0, 220.0),
                ],
                weapon_impact: Some(WeaponImpact { before: m_before, after: m_after }),
            },
            duration: "4 min".into(),
            addiction_risk: Some(20),
        });
        assert_no_overlaps("buffout_melee", &buffout, ViewMode::Hover, 400.0);
        assert_no_overlaps("buffout_melee", &buffout, ViewMode::Inspect, 800.0);
        let bf_in = layout_quick_view(&buffout, ViewMode::Inspect, &fonts, 800.0);
        let bftxt: String = bf_in.pieces.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join(" ");
        assert!(bftxt.contains("Normal") && bftxt.contains("Burst DPS") && bftxt.contains("Strength") && bftxt.contains("Total damage"));

        // Irradiated food: HP is good, +Rads is bad (Ink::Bad)
        assert!(!higher_is_better_av(fnv_game::aid::RAD_LEVEL));
        assert!(!higher_is_better_av(fnv_game::aid::DEHYDRATION));
        let cram = QuickViewModel::Consumable(ConsumableView {
            name: "Cram".into(),
            kind: ConsumableKind::Healing {
                hp_before: 160,
                hp_after: 185,
                hp_max: 200,
                heal_amount: 25,
                side_effects: vec![BonusRow { label: "Rads".into(), before: 0.0, after: 5.0, suffix: "", higher_is_better: false }],
            },
            duration: "5 s".into(),
            addiction_risk: None,
        });
        assert_no_overlaps("cram", &cram, ViewMode::Hover, 400.0);
        assert_no_overlaps("cram", &cram, ViewMode::Inspect, 800.0);
        let cram_h = layout_quick_view(&cram, ViewMode::Hover, &fonts, 400.0);
        assert!(cram_h.pieces.iter().any(|p| p.text == "+5" && p.ink == Ink::Bad), "+5 Rads must render in Ink::Bad");

        let steady = QuickViewModel::Consumable(ConsumableView {
            name: "Steady".into(),
            kind: ConsumableKind::AccuracyChem {
                weapon_name: "Silenced .22 Pistol".into(),
                hip_spread_before: 1.28,
                hip_spread_after: 0.39,
                hip_cm_before: 56,
                hip_cm_after: 17,
                aim_spread_before: 0.69,
                aim_spread_after: 0.39,
                aim_cm_before: 30,
                aim_cm_after: 17,
            },
            duration: "60 s".into(),
            addiction_risk: Some(20),
        });
        assert_no_overlaps("steady", &steady, ViewMode::Hover, 400.0);
        assert_no_overlaps("steady", &steady, ViewMode::Inspect, 800.0);

        let craft = QuickViewModel::Craft(CraftView {
            name: "Wonderglue".into(),
            recipe_name: "Weapon Repair Kit".into(),
            skill_name: Some("Repair".into()),
            skill_have: 50,
            skill_need: 50,
            can_craft_after: true,
            ingredients: vec![CraftIngredient { name: "Wonderglue".into(), owned: 0, needed: 1, is_target: true }],
            in_inventory: 0,
            weight: 1.0,
            base_value: 10,
            carried_weight: 197.0,
            max_weight: 200.0,
        });
        assert_no_overlaps("craft", &craft, ViewMode::Hover, 400.0);
        assert_no_overlaps("craft", &craft, ViewMode::Inspect, 520.0);

        let misc = QuickViewModel::Misc(MiscView {
            name: "Fission Battery".into(),
            in_inventory: 0,
            weight: 6.0,
            base_value: 75,
            carried_weight: 197.0,
            max_weight: 200.0,
            ammo_effects: Vec::new(),
            hidden_on_hover: false,
        });
        assert_no_overlaps("misc", &misc, ViewMode::Hover, 400.0);
        assert_no_overlaps("misc", &misc, ViewMode::Inspect, 520.0);
    }
}
