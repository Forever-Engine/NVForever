//! Thin ECS resources, system sets, data mirrors and host callbacks bridging
//! `nvforever` into `nvf-coop-host` without giving `nvf-coop-host` any
//! dependency on `nvforever`.

use bevy::prelude::*;
use fnv_combat::data::WeaponStats;
use fnv_combat::melee::NextAttack;
use fnv_nav::Space;
use fnv_sim::FormId;
use nvf_coop::net::{EmoteState, LightLook};
use nvf_play::combat::Combat;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// Jump step threshold (game units) separating a walk step from a teleport (`nav::JUMP_STEP`).
pub const JUMP_STEP: f32 = 512.0;

/// Maximum single-frame catch-up distance for guest NPCs (`residents::CATCH_UP_MAX`).
pub const CATCH_UP_MAX: f32 = 128.0;

/// Left and Right Mobility Condition indices in `PlayerLimbs` (`limping::LEGS`).
pub const LEGS: [u16; 2] = [29, 30];

/// System sets anchoring `nvf-coop-host` systems and `nvforever::coop_bridge` adapters
/// in the exact runtime order.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CoopSet {
    PreLobby,
    Lobby,
    Send,
    TakeEvents,
    Social,
    ShareDoors,
    Areas,
    ShareNpcs,
    Replicate,
    FollowLooks,
    FollowNpcs,
    Sneak,
    PostFollow,
    SceneShare,
    Downed,
    ReviveBodies,
    ReplHud,
    /// Ordered `.after(PlaySet::Sync)` and (in host) `.before(locomotion::walk_test)`.
    DrawAndPuppets,
    StandIns,
    SecondListener,
    Draw,
    OneBodyEach,
    PostDraw,
    PeerOutputs,
    FarFights,
    CorpsesOut,
    CorpsesIn,
    ReactionsOut,
    ReactionsIn,
    RemoteLimps,
    StealthFields,
    SendUses,
    EndOwnHeldIdle,
    /// Ordered in host `.before(handoff::leave)`.
    BeforeHandoffLeave,
    /// Ordered in host `.before(window_mode::ApplyWindowMode)`.
    BeforeWindowMode,
    /// Split-screen `p1_quits` in `Last`.
    P1Quits,
}

/// Application callbacks registered once at startup by `nvforever::coop_bridge::connect`.
pub struct Host {
    pub register_coop_systems: fn(&mut App),
    pub register_split_systems: fn(&mut App),
    pub redact: fn(&str) -> String,
    pub command_line: fn() -> Vec<String>,
    pub restart_args: fn(&[String]) -> Vec<String>,
    pub spawn_peer_light: fn(&mut Commands, u8, LightLook, Transform) -> Entity,
    pub gun_reach_projectile: fn(&Combat, FormId, &WeaponStats, f32) -> Option<f32>,
    pub is_gun: fn(&Combat, &WeaponStats, FormId) -> bool,
    pub gun_engage: fn(f32, f32, f32, f32) -> (f32, f32),
    pub melee_engage: fn(f32) -> (f32, f32),
    pub next_unit: fn(&mut u64) -> f32,
    pub off_ground: fn(&fnv_phys::Character, bool) -> bool,
    pub flashlight_placement: fn([f32; 3], f32, f32) -> Transform,
}

static HOST: OnceLock<Host> = OnceLock::new();

/// Connect `nvforever` host callbacks. Idempotent across restarts.
pub fn connect(hooks: Host) {
    let _ = HOST.set(hooks);
}

/// Connected host callbacks, or `None` in standalone `nvf-coop-host` unit tests.
pub fn try_host() -> Option<&'static Host> {
    HOST.get()
}

pub fn redact(text: &str) -> String {
    try_host().map_or_else(|| text.to_string(), |h| (h.redact)(text))
}

pub fn command_line() -> Vec<String> {
    try_host().map_or_else(Vec::new, |h| (h.command_line)())
}

pub fn restart_args(line: &[String]) -> Vec<String> {
    (try_host().expect("split-screen host connected").restart_args)(line)
}

pub fn spawn_peer_light(commands: &mut Commands, id: u8, look: LightLook, place: Transform) -> Entity {
    if let Some(h) = try_host() {
        let e = (h.spawn_peer_light)(commands, id, look, place);
        commands.entity(e).insert(CoopPeerLight(id, look));
        e
    } else {
        commands.spawn((CoopPeerLight(id, look), place)).id()
    }
}

pub fn gun_reach_projectile(c: &Combat, id: FormId, ws: &WeaponStats, range_mult: f32) -> Option<f32> {
    if let Some(h) = try_host() {
        return (h.gun_reach_projectile)(c, id, ws, range_mult);
    }
    let range = c
        .forms
        .chain(id, None)
        .and_then(|ch| ch.projectile)
        .and_then(|p| c.forms.projectiles.get(&p))
        .map_or(0.0, |p| p.range);
    (range > 0.0).then_some(range)
}

pub fn is_gun(c: &Combat, ws: &WeaponStats, id: FormId) -> bool {
    (try_host().expect("co-op host connected").is_gun)(c, ws, id)
}

pub fn gun_engage(max_range: f32, range_mult: f32, projectile_range: f32, blast: f32) -> (f32, f32) {
    (try_host().expect("co-op host connected").gun_engage)(max_range, range_mult, projectile_range, blast)
}

pub fn melee_engage(arm_reach: f32) -> (f32, f32) {
    (try_host().expect("co-op host connected").melee_engage)(arm_reach)
}

pub fn next_unit(rng: &mut u64) -> f32 {
    (try_host().expect("co-op host connected").next_unit)(rng)
}

/// World information owned by the application and used when guests travel.
pub trait CoopWorld {
    fn world_id(&self) -> u32;
    fn space_name(&self, space: Space) -> String;
}

/// A thrown body can be waiting to enter physics or already simulated.
pub trait ThrownBody: Component<Mutability = bevy::ecs::component::Mutable> {
    fn live(&self) -> bool;
    fn set_velocity(&mut self, velocity: [f32; 3]);
}

/// Flashlight transform ahead of `eye` (`flashlight::placement`).
pub fn flashlight_placement(eye: [f32; 3], heading: f32, pitch: f32) -> Transform {
    if let Some(h) = try_host() {
        return (h.flashlight_placement)(eye, heading, pitch);
    }
    const AHEAD: f32 = 14.0;
    const DOWN: f32 = 6.0;
    let at = [eye[0] + AHEAD * heading.sin(), eye[1] + AHEAD * heading.cos(), eye[2] - DOWN];
    Transform::from_translation(nvf_play::space::to_bevy(at))
        .with_rotation(nvf_play::space::look_rotation(heading, pitch))
}

// ---------------------------------------------------------------------------
// Thin mirror resources, components, and messages synced by `coop_bridge`
// ---------------------------------------------------------------------------

/// Sampled state of `nvforever::handoff::Handoff`.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostHandoff {
    pub leaving: bool,
    pub loading: bool,
    pub new_run: Option<u32>,
}

/// Sampled/written state of `nvforever::death_cam::DeathCam`.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostDeathCam {
    pub down: bool,
    pub revived_hold: bool,
    pub downed_in_coop: bool,
}

/// Sampled/written state of `nvforever::player_knockdown::PlayerKnockdown`.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostKnockdown {
    pub lying: bool,
    pub revived: bool,
}

/// Current local flashlight wire look (`FlashlightLook::wire`).
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq)]
pub struct HostFlashlightWire(pub LightLook);

/// Marker attached to peer flashlight entities so `coop::peer_lights` tracks look changes.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct CoopPeerLight(pub u8, pub LightLook);

/// Sampled state of `nvforever::emote_play::LocalEmote`.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq)]
pub struct CoopLocalEmote {
    pub state: EmoteState,
}

/// Written by `coop::peer_emotes`, synced to `nvforever::emote_play::PeerEmotes`.
#[derive(Resource, Default, Debug, Clone, PartialEq)]
pub struct CoopPeerEmotes(pub Vec<(u32, EmoteState)>);

/// Written by `coop::peer_pipboys`, synced to `nvforever::puppet_pipboy::PeerPipboys`.
#[derive(Resource, Default, Debug, Clone, PartialEq, Eq)]
pub struct CoopPeerPipboys(pub Vec<u32>);

/// Drained from `nvforever::puppet_use::LocalUse` for `coop::send_uses`.
#[derive(Resource, Default, Debug, Clone, PartialEq, Eq)]
pub struct CoopLocalUse(pub Vec<u8>);

/// Written by `coop::peer_uses`, drained into `nvforever::puppet_use::PeerUses`.
#[derive(Resource, Default, Debug, Clone, PartialEq, Eq)]
pub struct CoopPeerUses(pub Vec<(u32, u8)>);

/// Written by `coop::swimmers`, synced to `nvforever::swimming::Swimmers`.
#[derive(Resource, Default, Debug, Clone, PartialEq, Eq)]
pub struct CoopSwimmers(pub HashSet<u32>);

/// Written by `coop::stealth::fields`, synced to `nvforever::stealth_field::HostFields`.
#[derive(Resource, Default, Debug, Clone, PartialEq)]
pub struct CoopHostFields(pub Option<HashMap<u32, f64>>);

/// Written by `coop::acts::remote_limps`, synced to `nvforever::limping::RemoteLimps`.
#[derive(Resource, Default, Debug, Clone, PartialEq, Eq)]
pub struct CoopRemoteLimps(pub HashMap<u32, bool>);

/// Forwarded from `nvforever::deaths::HitReacted` for `coop::acts::reactions_out`.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostHitReacted {
    pub form_id: u32,
    pub location: i32,
}

/// Trigger set by `coop::scene::end_own_held_idle` for host `PlayerIdles`.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct StopHeldPlayerIdles(pub bool);

/// Standalone rig marker for `one_body_each` unit tests.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActorRigRef(pub u32);

/// Standalone equipment marker for `one_body_each` unit tests.
#[derive(Component, Debug, Clone, PartialEq, Eq)]
pub struct CoopPuppetEquipment(pub CoopEquipment);

/// Mirror of `nvforever::outfits::Equipment`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoopEquipment {
    pub worn: Vec<FormId>,
    pub weapon: Option<FormId>,
    pub weapon_mods: u8,
}

/// Mirror of `nvforever::attack_anims::Move`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AttackMove {
    #[default]
    Attack,
    BlockHit,
    Recoil,
    Reload,
    ReloadRound,
}

/// Mirror of `nvforever::attack_anims::Power`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AttackPower {
    Normal,
    Forward,
    Back,
    Left,
    Right,
}

impl AttackPower {
    pub const ALL: [AttackPower; 5] = [
        AttackPower::Normal,
        AttackPower::Forward,
        AttackPower::Back,
        AttackPower::Left,
        AttackPower::Right,
    ];
}

/// Mirror of `nvforever::attack_anims::SwingPick`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AttackSwingPick {
    pub next: Option<NextAttack>,
    pub rolls: [f32; 2],
    pub turn: Option<u8>,
}

/// Mirror of `nvforever::attack_anims::PlayAttack`.
#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct CoopPlayAttack {
    pub actor: u32,
    pub weapon: Option<FormId>,
    pub melee: bool,
    pub sights: bool,
    pub kind: AttackMove,
    pub power: Option<AttackPower>,
    pub swing: Option<AttackSwingPick>,
}

/// Mirror of `nvforever::npc_combat::PuppetPose`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PuppetPose {
    pub pitch: f32,
    pub weapon: Option<FormId>,
    pub sights: bool,
    pub crouched: bool,
    pub blocking: bool,
}

/// Mirror of `nvforever::residents::RemotePose`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RemotePose {
    pub feet: [f32; 3],
    pub heading: f32,
    pub moving: bool,
    pub furniture: Option<(u32, bool)>,
    pub space: u32,
    pub in_air: bool,
}

impl RemotePose {
    /// Same rule as `nvforever::residents::RemotePose::walks`.
    pub fn walks(&self, distance: f32, dt: f32) -> bool {
        let reach = if self.moving { JUMP_STEP } else { CATCH_UP_MAX };
        self.furniture.is_none() && dt > 0.0 && distance >= 15.0 * dt && distance <= reach
    }
}

/// Mirror of `nvforever::nav::Who` for puppet drawing.
#[derive(Clone, Copy, Debug)]
pub struct PuppetWho {
    pub reference: u32,
    pub base: u32,
    pub creature: bool,
    pub scale: f32,
    pub strafe: bool,
    pub air: bool,
    pub jumped: bool,
    pub at_once: bool,
}

// ---------------------------------------------------------------------------
// Zero-copy host adapter traits implemented in `nvforever::coop_bridge`
// ---------------------------------------------------------------------------

pub trait FightersWrite {
    fn set_puppet(&mut self, actor: u32, pose: Option<PuppetPose>);
}

pub trait FightersRead {
    fn pitch(&self, actor: u32) -> Option<f32>;
    fn sights(&self, actor: u32) -> bool;
    fn weapon(&self, actor: u32) -> Option<FormId>;
    fn blocking(&self, actor: u32) -> bool;
    fn block_hits(&self, actor: u32) -> u8;
}

pub trait SendHost {
    fn player_equipment(&self, sim: &fnv_sim::World<'_>) -> Option<CoopEquipment>;
}

#[cfg(test)]
pub struct NoopSendHost;
#[cfg(test)]
impl SendHost for NoopSendHost {
    fn player_equipment(&self, _sim: &fnv_sim::World<'_>) -> Option<CoopEquipment> {
        None
    }
}

pub trait TakeEventsHost: FightersWrite {
    fn set_look(&mut self, reference: u32, look: Option<fnv_actor::Look>);
}

#[cfg(test)]
pub struct NoopTakeEventsHost;
#[cfg(test)]
impl FightersWrite for NoopTakeEventsHost {
    fn set_puppet(&mut self, _actor: u32, _pose: Option<PuppetPose>) {}
}
#[cfg(test)]
impl TakeEventsHost for NoopTakeEventsHost {
    fn set_look(&mut self, _reference: u32, _look: Option<fnv_actor::Look>) {}
}

pub trait StandInsHost {
    fn actor_forms(&self) -> Option<&fnv_actor::ActorForms>;
    fn move_look(&mut self, from: u32, to: u32);
}

#[cfg(test)]
pub struct NoopStandInsHost;
#[cfg(test)]
impl StandInsHost for NoopStandInsHost {
    fn actor_forms(&self) -> Option<&fnv_actor::ActorForms> {
        None
    }
    fn move_look(&mut self, _from: u32, _to: u32) {}
}

pub trait DrawHost {
    fn actor_forms(&self) -> Option<&fnv_actor::ActorForms>;
    fn root_exists(&self, e: Entity) -> bool;
    fn despawn_bodies(&mut self, world_root: Entity, keep: &HashMap<u32, Option<Entity>>) -> HashSet<Entity>;
    fn is_lying(&self, e: Entity) -> bool;
    fn seat_state(&self, e: Entity) -> Option<(bool, bool, bool)>;
    fn insert_get_up(&mut self, e: Entity);
    fn insert_sit_on(&mut self, e: Entity, furniture: u32);
    #[allow(clippy::too_many_arguments)]
    fn show_actor(
        &mut self,
        world_root: Entity,
        visible: bool,
        sim: Option<&fnv_sim::World<'_>>,
        who: PuppetWho,
        spawned: &mut bool,
        root: &mut Option<Entity>,
        feet_yaw: ([f32; 3], f32),
        moving: bool,
        dt: f32,
    ) -> Result<(), &'static str>;
    fn set_puppet_velocity(&mut self, e: Entity, motion: Option<[f32; 2]>, yaw: f32);
    fn apply_puppet_gear(&mut self, e: Entity, gear: CoopEquipment);
    fn set_puppet_drawn(&mut self, e: Entity, drawn: bool);
    fn set_puppet_sneaking(&mut self, e: Entity, sneaking: bool);
    fn set_fighter_puppet(&mut self, reference: u32, pose: Option<PuppetPose>);
    fn write_attack(&mut self, attack: CoopPlayAttack);
}

pub trait OneBodyHost {
    fn collect_rigs(&self, out: &mut Vec<(Entity, u32)>);
    fn despawn(&mut self, e: Entity);
}

pub trait AreasHost<W> {
    fn guest_arrives(&mut self, player: u8, area: fnv_ai::LoadedArea, others: Vec<fnv_ai::LoadedArea>);
    fn interior(&self) -> Option<u32>;
    fn is_loaded(&self, cell: (i32, i32)) -> bool;
    fn coop_areas(&self) -> &[fnv_ai::LoadedArea];
    fn set_coop_areas(&mut self, areas: Vec<fnv_ai::LoadedArea>);
    fn clear_coop_areas(&mut self);
    fn simulated_undrawn(&self, world: &W) -> Vec<(u32, u32, Space, [f32; 3], f32, bool)>;
    fn ai_seconds(&self) -> f64;
}

pub trait FarCombatHost<W> {
    fn has_residents(&self) -> bool;
    fn simulated_undrawn(&self, world: &W) -> Vec<(u32, u32, Space, [f32; 3], f32, bool)>;
    fn land_height(&self, world: &W, ws: u32, x: f32, y: f32) -> Option<f32>;
}

/// Snapshot of one drawn NPC read by `share_npcs`.
#[derive(Clone, Copy, Debug)]
pub struct DrawnActorView {
    pub reference: u32,
    pub translation: Vec3,
    pub heading: f32,
    pub moving: bool,
    pub weapon_drawn: bool,
    pub stance_drawn: bool,
    pub sneaking: bool,
    pub swimming: bool,
    pub in_air: bool,
    pub limping: bool,
    pub dying: bool,
    pub visible: bool,
    pub furniture: Option<(u32, bool, bool)>,
    pub dressed_weapon: Option<FormId>,
}

pub trait ShareNpcsHost<W>: FightersRead {
    fn clear_non_host_attacks(&mut self);
    fn take_host_attacks(&mut self) -> (Vec<CoopPlayAttack>, Vec<(CoopPlayAttack, u8)>);
    fn has_coop_areas(&self) -> bool;
    fn simulated_poses(&self, world: &W) -> Vec<(u32, u32, Space, [f32; 3], f32, bool)>;
    fn in_cells(&self, world: &W, space: Space, feet: [f32; 3]) -> bool;
    fn rolls(&self) -> HashMap<u32, u32>;
    fn level(&self, reference: u32) -> fnv_sim::zones::LevelAt;
    fn being_put_on(&self) -> HashMap<u32, u32>;
    fn walker_of(&self, reference: u32) -> Option<(Space, [f32; 3], f32)>;
    fn furniture_of(&self, reference: u32) -> Option<u32>;
    fn for_each_drawn_actor(&self, f: &mut dyn FnMut(DrawnActorView));
}

pub trait ReplicateHost {
    fn nav_graph(&self) -> Option<&fnv_nav::NavGraph>;
    fn rolls(&self) -> HashMap<u32, u32>;
    fn level(&self, reference: u32) -> fnv_sim::zones::LevelAt;
    fn redraw(&mut self, reference: u32);
}

#[cfg(test)]
pub struct NoopReplicateHost;
#[cfg(test)]
impl ReplicateHost for NoopReplicateHost {
    fn nav_graph(&self) -> Option<&fnv_nav::NavGraph> {
        None
    }
    fn rolls(&self) -> HashMap<u32, u32> {
        HashMap::new()
    }
    fn level(&self, _reference: u32) -> fnv_sim::zones::LevelAt {
        fnv_sim::zones::LevelAt::plain(0)
    }
    fn redraw(&mut self, _reference: u32) {}
}

pub type ResolvedLookSummary = (FormId, bool, FormId, Vec<FormId>);

pub trait FollowLooksHost {
    fn has_actor_world(&self) -> bool;
    fn resolve_summary(&self, base: u32, reference: u32) -> Option<ResolvedLookSummary>;
    fn level(&self, reference: u32) -> fnv_sim::zones::LevelAt;
    fn set_level(&self, reference: u32, level: fnv_sim::zones::LevelAt);
    fn rolls(&self, reference: u32) -> u32;
    fn set_rolls(&self, reference: u32, rolls: u32);
    fn redraw(&mut self, reference: u32) -> bool;
}

pub struct FollowBodyIn {
    pub reference: u32,
    pub marked: bool,
    pub dying: bool,
}

pub enum FollowBodyOut {
    Skip,
    ClearRemote,
    Drive {
        ensure_remote: bool,
        drawn: bool,
        sneaking: bool,
        puppet_pose: Option<PuppetPose>,
        attacks: Vec<CoopPlayAttack>,
    },
}

pub trait FollowNpcsHost {
    fn has_walker(&self, id: u32) -> bool;
    fn clear_guest_state(&mut self);
    fn drawn_positions(&self) -> Vec<(u32, [f32; 3])>;
    fn drawn_translation(&self, reference: u32) -> Option<Vec3>;
    fn furniture_of(&self, reference: u32) -> Option<u32>;
    fn top_speed(&self, reference: u32) -> Option<f32>;
    fn set_remote(&mut self, poses: HashMap<u32, RemotePose>);
    fn drive_actors(&mut self, f: &mut dyn FnMut(FollowBodyIn, Option<&fnv_actor::ActorForms>) -> FollowBodyOut);
}

pub enum GetupStartResult {
    NotReady,
    NoCorpse,
    Started {
        pelvis: Vec3,
        head: Vec3,
        length: f32,
        side: usize,
        clip_name: String,
    },
}

pub trait ReviveBodiesHost {
    fn has_puppet(&self, e: Entity) -> bool;
    fn pelvis_game(&self, e: Entity) -> Option<[f32; 3]>;
    fn start_getup(&mut self, e: Entity, feet_yaw: Option<([f32; 3], f32)>) -> GetupStartResult;
    fn align_getup(&mut self, e: Entity, pelvis: Vec3, head: Vec3) -> Option<(Quat, Vec3, f32, f32)>;
    fn pose_rising(&mut self, e: Entity, rotation: Quat, translation: Vec3);
    fn finish_getup(&mut self, e: Entity);
}

pub trait ReactionsInHost {
    fn locomotion_refs(&self) -> HashSet<u32>;
}

pub trait CorpsesOutHost {
    fn for_each_resting(&self, f: &mut dyn FnMut(u32, &[Option<fnv_collide::Iso>]));
    fn is_resting(&self, id: u32) -> bool;
}

pub trait CorpsesInHost {
    fn apply_pose(&mut self, id: u32, pose: Vec<Option<fnv_collide::Iso>>);
}

#[cfg(test)]
pub(crate) mod test_helpers {
    use super::*;
    use fnv_sim::forms::{ActorBase, BaseData, BaseForm, Entry};

    #[derive(Default)]
    pub(crate) struct TestFighters {
        pub puppets: HashMap<u32, PuppetPose>,
        pub hits: HashMap<u32, u8>,
    }

    impl FightersWrite for TestFighters {
        fn set_puppet(&mut self, actor: u32, pose: Option<PuppetPose>) {
            match pose {
                Some(p) => {
                    self.puppets.insert(actor, p);
                }
                None => {
                    self.puppets.remove(&actor);
                }
            }
        }
    }

    impl FightersRead for TestFighters {
        fn pitch(&self, actor: u32) -> Option<f32> {
            self.puppets.get(&actor).map(|p| p.pitch)
        }
        fn sights(&self, actor: u32) -> bool {
            self.puppets.get(&actor).is_some_and(|p| p.sights)
        }
        fn weapon(&self, actor: u32) -> Option<FormId> {
            self.puppets.get(&actor).and_then(|p| p.weapon)
        }
        fn blocking(&self, actor: u32) -> bool {
            self.puppets.get(&actor).is_some_and(|p| p.blocking)
        }
        fn block_hits(&self, actor: u32) -> u8 {
            self.hits.get(&actor).copied().unwrap_or(0)
        }
    }

    pub(crate) struct WorldData {
        pub lo: &'static fnv_esm::LoadOrder<'static>,
        pub schema: &'static fnv_esm::Schema,
    }

    pub(crate) fn empty_world_data() -> WorldData {
        WorldData {
            lo: Box::leak(Box::new(fnv_esm::LoadOrder::new(&[]).unwrap())),
            schema: Box::leak(Box::new(
                fnv_esm::Schema::load_dir(
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/fnv"),
                )
                .unwrap(),
            )),
        }
    }

    pub(crate) fn actor_forms(entries: Vec<Entry>) -> fnv_sim::FormStore {
        const OTHER: FormId = FormId(2);
        let mut forms = fnv_sim::FormStore::default();
        forms.sigs.insert(OTHER, *b"NPC_");
        forms.bases.insert(
            OTHER,
            BaseForm {
                id: OTHER,
                sig: *b"NPC_",
                edid: None,
                name: None,
                script: None,
                prompt: None,
                voice_filter: false,
                data: BaseData::Actor(ActorBase {
                    entries,
                    attributes: None,
                }),
            },
        );
        forms
    }

    pub(crate) fn game(world: fnv_sim::World<'static>) -> fnv_game::game::Game<'static> {
        let empty = empty_world_data();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../schemas/script/functions.json");
        let json = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let table = fnv_script::FunctionTable::load(&path).unwrap();
        let data = Box::leak(Box::new(fnv_game::GameData::build(
            empty.lo,
            empty.schema,
            table,
            &json,
            world.placed,
        )));
        fnv_extender::new_game(data, world, Default::default())
    }
}
