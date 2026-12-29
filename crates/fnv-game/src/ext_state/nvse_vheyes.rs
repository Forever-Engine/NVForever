//! The state `nvse_vheyes` keeps in `Game`: plain data, apart from the functions that
//! work on it (#9648).

use crate::game::Game;
use fnv_script::vm::XVal;
use fnv_sim::FormId;
use std::collections::HashMap;

/// vheyes-nvse's session state.
#[derive(Debug, Default)]
pub struct VheyesState {
    pub moon: MoonLook,
    /// The moon's angle as the engine's sky last told ([`Game::set_moon_angle`]).
    pub moon_angle: f64,
    /// QueueRefClone's stamps: reference -> its base's model path (lower case) when last
    /// acknowledged.
    pub stamps: HashMap<FormId, String>,
    /// DeferRefUpdate3D's waiting references, with their stamp flags.
    pub deferred: Vec<(FormId, bool)>,
    /// References whose 3D the engine should build again from their base's model.
    pub rebuild: Vec<FormId>,
    /// References currently queued specifically by VHeyes `QueueRef3D` (separate from
    /// ordinary `Update3D` refreshes) until `Game::take_rebuild_3d` drains them.
    pub clone_queue: Vec<FormId>,
    /// ArmQueuedConsoleCommand: the frame the queued lines run at.
    pub armed: Option<u64>,
    /// Stewie's Tweaks `bRememberWeaponAmmos` stored ammo per player weapon base form:
    /// weapon base `FormId` -> `(ammo_form, clip_rounds)`.
    pub stored_ammo: HashMap<FormId, (FormId, i32)>,
    /// Optional host override for `bRememberWeaponAmmos` (`keep_chosen_ammo`):
    /// `Some(v)` overrides Stewie INI files; `None` defers to Stewie INI files.
    pub remember_weapon_ammos: Option<bool>,
}

impl Game<'_> {
    /// Whether Stewie's Tweaks `bRememberWeaponAmmos` is active: an explicit host
    /// override (`set_remember_weapon_ammos`) takes precedence over Stewie INI files in
    /// `mod_files`.
    pub fn remember_weapon_ammos_enabled(&self) -> bool {
        match self.vheyes.remember_weapon_ammos {
            Some(enabled) => enabled,
            None => crate::stewie_inis::query_value(&self.mod_files, "bRememberWeaponAmmos", "Tweaks")
                .and_then(|v| crate::stewie_inis::parse_ini_bool(&v))
                .unwrap_or(false),
        }
    }

    /// Explicitly override `bRememberWeaponAmmos` tracking for VHeyes stored-ammo
    /// getters (`true` or `false` takes precedence over Stewie INI files).
    pub fn set_remember_weapon_ammos(&mut self, enabled: bool) {
        self.vheyes.remember_weapon_ammos = Some(enabled);
    }

    /// Clear any explicit host override so `remember_weapon_ammos_enabled` defers to
    /// Stewie INI files again.
    pub fn clear_remember_weapon_ammos_override(&mut self) {
        self.vheyes.remember_weapon_ammos = None;
    }

    /// Record stored ammo `(ammo, rounds)` for a player weapon base form.
    pub fn set_stored_ammo(&mut self, weapon: FormId, ammo: FormId, rounds: i32) {
        self.vheyes.stored_ammo.insert(weapon, (ammo, rounds));
    }

    /// Read stored ammo `(ammo, rounds)` for a player weapon base form, if any.
    pub fn stored_ammo_of(&self, weapon: FormId) -> Option<(FormId, i32)> {
        self.vheyes.stored_ammo.get(&weapon).copied()
    }

    /// Prune stored-ammo entries whose weapon base form is no longer carried by the
    /// player (`count == 0`), preserving entries while at least one copy remains.
    pub fn prune_unowned_stored_ammo(&mut self) {
        if self.vheyes.stored_ammo.is_empty() {
            return;
        }
        self.vheyes.stored_ammo.retain(|&weapon, _| {
            self.world.item_count(FormId::PLAYER_REF, weapon).unwrap_or(0) > 0
        });
    }

    /// Snapshot the player's loaded ammo type and clip rounds on first equip of `weapon`
    /// while `bRememberWeaponAmmos` is enabled [observed: 2026-12-29,
    /// `tools/capture/nvse/catalogs/vheyes_stored_ammo_20261229.json`,
    /// `vh_sa_01_stored_ammo_lifecycle`; design/partial: preserves any existing stored
    /// entry on re-equip rather than overwriting a partial clip, and when no runtime clip
    /// state exists yet falls back to the first carried compatible ammo and
    /// `min(clip_size, carried)`].
    pub(crate) fn record_stored_ammo_on_equip(&mut self, weapon: FormId) {
        if !self.remember_weapon_ammos_enabled() {
            return;
        }
        if self.vheyes.stored_ammo.contains_key(&weapon) {
            return;
        }
        if !self.world.resolve_item(weapon).is_some_and(|it| it.kind == fnv_sim::forms::ItemKind::Weapon) {
            return;
        }
        let choices = self.weapon_ammo(weapon);
        let mut chosen = None;
        let mut first = None;
        for a in choices {
            first = first.or(Some(a));
            let carried = self.world.inventory_mut(FormId::PLAYER_REF).map(|inv| inv.count(a)).unwrap_or(0);
            if carried > 0 {
                chosen = Some((a, carried));
                break;
            }
        }
        let Some((ammo, carried)) = chosen.or_else(|| first.map(|a| (a, 0))) else { return };
        let clip_size = match crate::live_reads::record_value(self, weapon, "DATA", "clip_size") {
            Some(XVal::Num(x)) if x > 0.0 => x as i32,
            _ => 0,
        };
        let rounds = clip_size.min(carried.max(0));
        self.vheyes.stored_ammo.insert(weapon, (ammo, rounds));
    }
}

/// The moon as scripts set it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MoonLook {
    /// SetMoonFull: full every night.
    pub full: bool,
    /// SetMoonDoom: the doom texture while full.
    pub doom: bool,
    /// SetMoonDoomSet: the per-phase doom textures.
    pub doom_set: bool,
    /// SetMoonScale's multiplier; `None`: the engine's size.
    pub scale: Option<f64>,
    /// SetMoonGrowth: base, per day, maximum, anchor day.
    pub growth: Option<(f64, f64, f64, f64)>,
    /// SetMoonShadowMult: the backing's multiplier and whether it applies with no scale.
    pub shadow: (f64, bool),
    pub fade: Option<MoonFade>,
}

/// A moon cross-fade (SetMoonFade).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MoonFade {
    pub start: f64,
    pub duration: f64,
    /// The looks applied at the invisible midpoint: doom set, doom texture, full.
    pub to: (bool, bool, bool),
    pub applied: bool,
}
