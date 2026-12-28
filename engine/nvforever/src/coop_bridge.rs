//! Thin host bridge connecting `nvforever`'s actor/world/combat/handoff systems into
//! `nvf-coop-host` without giving `nvf-coop-host` any dependency on `nvforever`.

use crate::actors::{ActorStats, ActorWorld};
use crate::attack_anims::{AttackTimes, Move, PlayAttack, Power, SwingPick};
use crate::limbs::ActorRig;
use crate::locomotion::{Dying, Locomotion};
use crate::nav::{body_velocity, show_actor, tr_heading, NavState, Who};
use crate::npc_combat::{Fighters, PuppetPose as HostPuppetPose};
use crate::outfits::{Equipment, PuppetEquipment};
use crate::ragdoll::{Corpse, Ragdolls};
use crate::residents::{RemotePose as HostRemotePose, Residents};
use crate::weapons::WeaponHold;
use crate::world::{Streamer, WorldData, WorldRoot};
use bevy::prelude::*;
use fnv_nav::Space;
use fnv_sim::FormId;
use nvf_assets::actor::ActorParts;
use nvf_assets::model::ModelCtx;
use nvf_coop::net::PlayerState;
use nvf_coop_host::coop::{self, Coop, Doing, Puppet, PuppetShot, Remote};
use nvf_coop_host::seams::{
    self, AreasHost, AttackMove, AttackPower, AttackSwingPick, CoopEquipment, CoopHostFields,
    CoopLocalEmote, CoopLocalUse, CoopPeerEmotes, CoopPeerPipboys, CoopPeerUses, CoopPlayAttack,
    CoopRemoteLimps, CoopSet, CoopSwimmers, CorpsesInHost, CorpsesOutHost, DrawHost,
    DrawnActorView, FarCombatHost, FightersRead, FightersWrite, FollowBodyIn, FollowBodyOut,
    FollowLooksHost, FollowNpcsHost, GetupStartResult, HostDeathCam, HostFlashlightWire,
    HostHandoff, HostHitReacted, HostKnockdown, OneBodyHost, PuppetPose, PuppetWho,
    ReactionsInHost, RemotePose, ReplicateHost, ReviveBodiesHost, SendHost, ShareNpcsHost,
    StandInsHost, StopHeldPlayerIdles, TakeEventsHost,
};
use nvf_play::combat::{ActorHit, Combat, CombatStats, ForcedHitReaction, RemoteHit};
use nvf_play::loading::Loading;
use nvf_play::lockpick::LockOpened;
use nvf_play::player::Player;
use nvf_play::sfx::{PlaySound, SecondListener, Sfx};
use nvf_play::{Location, PlayState, RefVisual};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Resource)]
struct HandoffSyncRegistered;

pub fn connect() {
    seams::connect(seams::Host {
        register_coop_systems,
        register_split_systems,
        redact: |s| crate::crash::redact(s).into_owned(),
        command_line: crate::command_line,
        restart_args: crate::restart_args,
        spawn_peer_light: crate::flashlight::peer_light,
        gun_reach_projectile: |c, id, ws, mult| crate::npc_combat::gun_reach_of(c, id, ws, mult).projectile,
        is_gun: crate::npc_combat::is_gun,
        gun_engage: |max_range, range_mult, projectile_range, blast| {
            let reach = crate::npc_combat::gun_reach(max_range, range_mult, projectile_range, blast);
            crate::npc_combat::engage(None, Some(reach))
        },
        melee_engage: |reach| crate::npc_combat::engage(Some(reach), None),
        next_unit: crate::npc_combat::next_unit,
        off_ground: crate::actor_jumps::off_ground,
        flashlight_placement: crate::flashlight::placement,
    });
}

fn ensure_handoff_sync(app: &mut App) {
    if app.world().contains_resource::<HandoffSyncRegistered>() {
        return;
    }
    app.insert_resource(HandoffSyncRegistered)
        .init_resource::<HostHandoff>()
        .add_systems(
            Update,
            sync_handoff
                .before(CoopSet::BeforeHandoffLeave)
                .before(CoopSet::BeforeWindowMode),
        )
        .add_systems(Last, sync_handoff.before(CoopSet::P1Quits));
}

fn register_split_systems(app: &mut App) {
    ensure_handoff_sync(app);
    app.configure_sets(
        Update,
        CoopSet::BeforeWindowMode.before(crate::window_mode::ApplyWindowMode),
    );
}

impl nvf_coop_host::seams::CoopWorld for WorldData {
    fn world_id(&self) -> u32 { self.world }
    fn space_name(&self, space: Space) -> String { crate::nav::space_name(self, space) }
}

impl nvf_coop_host::seams::ThrownBody for Corpse {
    fn live(&self) -> bool { self.live }
    fn set_velocity(&mut self, velocity: [f32; 3]) { self.velocity = velocity; }
}

fn register_coop_systems(app: &mut App) {
    coop::register_body_systems::<Corpse>(app);
    ensure_handoff_sync(app);
    app.configure_sets(
        Update,
        (
            CoopSet::BeforeHandoffLeave.before(crate::handoff::leave),
            CoopSet::DrawAndPuppets.before(crate::locomotion::walk_test),
        ),
    )
    // Input mirrors synced before coop systems consume them.
    .add_systems(Update, sync_send_inputs.before(CoopSet::Send).run_if(coop::coop_runs))
    .add_systems(Update, sync_local_use.before(CoopSet::SendUses))
    .add_systems(Update, sync_death_cam_in.before(CoopSet::Downed).run_if(coop::coop_runs))
    .add_systems(Update, sync_hit_reacted.before(CoopSet::ReactionsOut).run_if(coop::coop_runs))
    // Output mirrors flushed right after coop systems write them.
    .add_systems(Update, flush_knockdown_revived.after(CoopSet::TakeEvents).run_if(coop::coop_runs))
    .add_systems(Update, flush_death_cam_out.after(CoopSet::Downed).run_if(coop::coop_runs))
    .add_systems(Update, flush_remote_limps.after(CoopSet::RemoteLimps).run_if(coop::coop_runs))
    .add_systems(Update, flush_host_fields.after(CoopSet::StealthFields))
    .add_systems(Update, flush_stop_held_idles.after(CoopSet::EndOwnHeldIdle).run_if(coop::coop_runs))
    .add_systems(
        Update,
        flush_peer_outputs
            .after(CoopSet::PeerOutputs)
            .in_set(CoopSet::PostDraw)
            .run_if(coop::coop_runs),
    )
    // Host-adapter systems dropped into their exact CoopSet chain slots.
    .add_systems(Update, bridge_send.in_set(CoopSet::Send).run_if(coop::coop_runs))
    .add_systems(Update, bridge_take_events.in_set(CoopSet::TakeEvents).run_if(coop::coop_runs))
    .add_systems(Update, bridge_coop_areas.in_set(CoopSet::Areas).run_if(coop::coop_runs))
    .add_systems(Update, bridge_far_fights.in_set(CoopSet::FarFights).run_if(coop::coop_runs))
    .add_systems(Update, bridge_share_npcs.in_set(CoopSet::ShareNpcs).run_if(coop::coop_runs))
    .add_systems(Update, bridge_replicate.in_set(CoopSet::Replicate).run_if(coop::coop_runs))
    .add_systems(Update, bridge_follow_looks.in_set(CoopSet::FollowLooks).run_if(coop::coop_runs))
    .add_systems(Update, bridge_follow_npcs.in_set(CoopSet::FollowNpcs).run_if(coop::coop_runs))
    .add_systems(Update, bridge_revive_bodies.in_set(CoopSet::ReviveBodies).run_if(coop::coop_runs))
    .add_systems(Update, bridge_stand_ins.in_set(CoopSet::StandIns).run_if(coop::coop_runs))
    .add_systems(Update, bridge_draw.in_set(CoopSet::Draw).run_if(coop::coop_runs))
    .add_systems(Update, bridge_one_body_each.in_set(CoopSet::OneBodyEach).run_if(coop::coop_runs))
    .add_systems(Update, bridge_reactions_in.in_set(CoopSet::ReactionsIn).run_if(coop::coop_runs))
    .add_systems(Update, bridge_corpses_out.in_set(CoopSet::CorpsesOut).run_if(coop::coop_runs))
    .add_systems(Update, bridge_corpses_in.in_set(CoopSet::CorpsesIn).run_if(coop::coop_runs));
}

// ---------------------------------------------------------------------------
// Conversion helpers between `nvf-coop-host::seams` and `nvforever` types
// ---------------------------------------------------------------------------

fn to_host_move(m: AttackMove) -> Move {
    match m {
        AttackMove::Attack => Move::Attack,
        AttackMove::BlockHit => Move::BlockHit,
        AttackMove::Recoil => Move::Recoil,
        AttackMove::Reload => Move::Reload,
        AttackMove::ReloadRound => Move::ReloadRound,
    }
}

fn from_host_move(m: Move) -> AttackMove {
    match m {
        Move::Attack => AttackMove::Attack,
        Move::BlockHit => AttackMove::BlockHit,
        Move::Recoil => AttackMove::Recoil,
        Move::Reload => AttackMove::Reload,
        Move::ReloadRound => AttackMove::ReloadRound,
    }
}

fn to_host_power(p: AttackPower) -> Power {
    match p {
        AttackPower::Normal => Power::Normal,
        AttackPower::Forward => Power::Forward,
        AttackPower::Back => Power::Back,
        AttackPower::Left => Power::Left,
        AttackPower::Right => Power::Right,
    }
}

fn from_host_power(p: Power) -> AttackPower {
    match p {
        Power::Normal => AttackPower::Normal,
        Power::Forward => AttackPower::Forward,
        Power::Back => AttackPower::Back,
        Power::Left => AttackPower::Left,
        Power::Right => AttackPower::Right,
    }
}

fn to_host_attack(a: CoopPlayAttack) -> PlayAttack {
    PlayAttack {
        actor: a.actor,
        weapon: a.weapon,
        melee: a.melee,
        sights: a.sights,
        kind: to_host_move(a.kind),
        power: a.power.map(to_host_power),
        swing: a.swing.map(|s| SwingPick {
            next: s.next,
            rolls: s.rolls,
            turn: s.turn,
        }),
    }
}

fn from_host_attack(a: PlayAttack) -> CoopPlayAttack {
    CoopPlayAttack {
        actor: a.actor,
        weapon: a.weapon,
        melee: a.melee,
        sights: a.sights,
        kind: from_host_move(a.kind),
        power: a.power.map(from_host_power),
        swing: a.swing.map(|s| AttackSwingPick {
            next: s.next,
            rolls: s.rolls,
            turn: s.turn,
        }),
    }
}

fn to_host_puppet_pose(p: PuppetPose) -> HostPuppetPose {
    HostPuppetPose {
        pitch: p.pitch,
        weapon: p.weapon,
        sights: p.sights,
        crouched: p.crouched,
        blocking: p.blocking,
    }
}

fn to_host_remote_pose(p: RemotePose) -> HostRemotePose {
    HostRemotePose {
        feet: p.feet,
        heading: p.heading,
        moving: p.moving,
        furniture: p.furniture,
        space: p.space,
        in_air: p.in_air,
    }
}

// ---------------------------------------------------------------------------
// Mirror sync systems
// ---------------------------------------------------------------------------

fn sync_handoff(
    src: Option<Res<crate::handoff::Handoff>>,
    mut dst: ResMut<HostHandoff>,
) {
    let next = src.as_deref().map_or_else(HostHandoff::default, |h| HostHandoff {
        leaving: h.leaving(),
        loading: h.loading(),
        new_run: h.new_run(),
    });
    if *dst != next {
        *dst = next;
    }
}

fn sync_send_inputs(
    flashlight_look: Option<Res<crate::flashlight::FlashlightLook>>,
    knockdown: Option<Res<crate::player_knockdown::PlayerKnockdown>>,
    local_emote: Option<Res<crate::emote_play::LocalEmote>>,
    mut wire: ResMut<HostFlashlightWire>,
    mut knock_mirror: ResMut<HostKnockdown>,
    mut emote_mirror: ResMut<CoopLocalEmote>,
) {
    let next_wire = flashlight_look
        .as_deref()
        .copied()
        .unwrap_or_default()
        .wire(nvf_play::interface::pipboy_rgb());
    if wire.0 != next_wire {
        wire.0 = next_wire;
    }
    let lying = knockdown.as_deref().is_some_and(|k| k.lying());
    if knock_mirror.lying != lying {
        knock_mirror.lying = lying;
    }
    let emote = local_emote.as_deref().map_or_else(Default::default, |e| e.state);
    if emote_mirror.state != emote {
        emote_mirror.state = emote;
    }
}

fn flush_knockdown_revived(
    mut mirror: ResMut<HostKnockdown>,
    mut knock: Option<ResMut<crate::player_knockdown::PlayerKnockdown>>,
) {
    if std::mem::take(&mut mirror.revived) {
        if let Some(k) = knock.as_deref_mut() {
            k.revived = true;
        }
    }
}

fn sync_death_cam_in(
    cam: Option<Res<crate::death_cam::DeathCam>>,
    mut mirror: ResMut<HostDeathCam>,
) {
    let next = cam.as_deref().map_or_else(HostDeathCam::default, |c| HostDeathCam {
        down: c.down(),
        revived_hold: c.revived_hold(),
        downed_in_coop: c.downed_in_coop,
    });
    if *mirror != next {
        *mirror = next;
    }
}

fn flush_death_cam_out(
    mirror: Res<HostDeathCam>,
    mut cam: Option<ResMut<crate::death_cam::DeathCam>>,
) {
    if let Some(c) = cam.as_deref_mut().filter(|c| c.downed_in_coop != mirror.downed_in_coop) {
        c.downed_in_coop = mirror.downed_in_coop;
    }
}

fn sync_local_use(
    mut src: Option<ResMut<crate::puppet_use::LocalUse>>,
    mut dst: ResMut<CoopLocalUse>,
) {
    if let Some(src) = src.as_deref_mut() {
        let pending = src.drain();
        if !pending.is_empty() {
            dst.0.extend(pending);
        }
    }
}

fn sync_hit_reacted(
    mut src: MessageReader<crate::deaths::HitReacted>,
    mut dst: MessageWriter<HostHitReacted>,
) {
    for h in src.read() {
        dst.write(HostHitReacted {
            form_id: h.form_id,
            location: h.location,
        });
    }
}

fn flush_remote_limps(
    src: Res<CoopRemoteLimps>,
    mut dst: Option<ResMut<crate::limping::RemoteLimps>>,
) {
    if src.is_changed() {
        if let Some(dst) = dst.as_deref_mut() {
            if dst.0 != src.0 {
                dst.0 = src.0.clone();
            }
        }
    }
}

fn flush_host_fields(
    src: Res<CoopHostFields>,
    mut dst: Option<ResMut<crate::stealth_field::HostFields>>,
) {
    if src.is_changed() {
        if let Some(dst) = dst.as_deref_mut() {
            if dst.0 != src.0 {
                dst.0 = src.0.clone();
            }
        }
    }
}

fn flush_stop_held_idles(
    mut trigger: ResMut<StopHeldPlayerIdles>,
    idles: Option<ResMut<crate::idles::PlayerIdles>>,
) {
    if !std::mem::take(&mut trigger.0) {
        return;
    }
    let Some(mut idles) = idles else { return };
    let crate::idles::PlayerIdles { first, third, .. } = &mut *idles;
    for (rig, slot) in [("first-person", first), ("third-person", third)] {
        if let Some(c) = slot
            .cur
            .as_mut()
            .filter(|c| c.holds && c.play.endless() && !c.play.ended())
        {
            info!("co-op: this guest's own idle {:#010X} on the {rig} rig held it in place without end after the host's scene let it go: ended (the scripts that end it run on the host)", c.idle);
            c.play.stop();
        }
    }
}

#[allow(clippy::type_complexity)]
fn flush_peer_outputs(
    swimmers: Res<CoopSwimmers>,
    pipboys: Res<CoopPeerPipboys>,
    mut uses: ResMut<CoopPeerUses>,
    emotes: Res<CoopPeerEmotes>,
    mut host_swimmers: Option<ResMut<crate::swimming::Swimmers>>,
    mut host_pipboys: Option<ResMut<crate::puppet_pipboy::PeerPipboys>>,
    mut host_uses: Option<ResMut<crate::puppet_use::PeerUses>>,
    mut host_emotes: Option<ResMut<crate::emote_play::PeerEmotes>>,
) {
    if swimmers.is_changed() {
        if let Some(out) = host_swimmers.as_deref_mut() {
            if out.0 != swimmers.0 {
                out.0 = swimmers.0.clone();
            }
        }
    }
    if pipboys.is_changed() {
        if let Some(out) = host_pipboys.as_deref_mut() {
            if out.0 != pipboys.0 {
                out.0 = pipboys.0.clone();
            }
        }
    }
    if !uses.0.is_empty() {
        let pending = std::mem::take(&mut uses.0);
        if let Some(out) = host_uses.as_deref_mut() {
            out.0.extend(pending);
        }
    }
    if emotes.is_changed() {
        if let Some(out) = host_emotes.as_deref_mut() {
            if out.0 != emotes.0 {
                out.0 = emotes.0.clone();
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Direct host-adapter Bevy systems
// ---------------------------------------------------------------------------

struct BridgeSendHost<'a>(Option<&'a ActorWorld>);
impl SendHost for BridgeSendHost<'_> {
    fn player_equipment(&self, sim: &fnv_sim::World<'_>) -> Option<CoopEquipment> {
        let e = Equipment::of(self.0?, Some(sim), FormId::PLAYER_REF.0)?;
        Some(CoopEquipment {
            worn: e.worn,
            weapon: e.weapon,
            weapon_mods: e.weapon_mods,
        })
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn bridge_send(
    coop: Res<Coop>,
    player: Option<Res<Player>>,
    loc: Option<Res<Location>>,
    state: Option<Res<State<PlayState>>>,
    loading: Option<Res<Loading>>,
    main_menu: Option<Res<nvf_play::main_menu::MainMenu>>,
    doing: Doing,
    actor_world: Option<Res<ActorWorld>>,
    locals: (
        Local<bool>,
        Local<bool>,
        Local<Option<PlayerState>>,
        Local<coop::acts::OwnLimp>,
    ),
) {
    coop::run_send(
        &coop,
        player.as_deref(),
        loc.as_deref(),
        state.as_deref(),
        loading.as_deref(),
        main_menu.as_deref(),
        &doing,
        locals,
        &BridgeSendHost(actor_world.as_deref()),
    );
}

struct BridgeTakeEventsHost<'a> {
    fighters: &'a mut Fighters,
    actor_world: Option<&'a ActorWorld>,
}

impl FightersWrite for BridgeTakeEventsHost<'_> {
    fn set_puppet(&mut self, actor: u32, pose: Option<PuppetPose>) {
        self.fighters.set_puppet(actor, pose.map(to_host_puppet_pose));
    }
}

impl TakeEventsHost for BridgeTakeEventsHost<'_> {
    fn set_look(&mut self, reference: u32, look: Option<fnv_actor::Look>) {
        if let Some(w) = self.actor_world {
            if let Ok(mut looks) = w.looks.lock() {
                match look {
                    Some(a) => {
                        looks.insert(reference, a);
                    }
                    None => {
                        looks.remove(&reference);
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn bridge_take_events(
    commands: Commands,
    (time, virt): (Res<Time>, Res<Time<Virtual>>),
    mut coop: ResMut<Coop>,
    mut fighters: ResMut<Fighters>,
    mut corner: Option<ResMut<nvf_play::corner_messages::CornerMessages>>,
    actor_world: Option<Res<ActorWorld>>,
    mut remote_hits: MessageWriter<RemoteHit>,
    (mut sim, mut script, combat, phys): (
        Option<ResMut<nvf_play::sim::SimState>>,
        Option<ResMut<nvf_play::script::ScriptState>>,
        Option<Res<Combat>>,
        Option<Res<nvf_play::phys::PhysState>>,
    ),
    (mut opened, mut locked_out): (
        MessageReader<LockOpened>,
        MessageReader<nvf_play::terminal::TerminalLockedOut>,
    ),
    (solo, mut knock, creator, player): (
        Option<Res<nvf_play::save::SoloBase>>,
        Option<ResMut<HostKnockdown>>,
        Option<Res<nvf_play::creator::CreatorData>>,
        Option<Res<Player>>,
    ),
    loc: Option<Res<Location>>,
    (mut social, mut audio, mut tables): (
        Option<ResMut<nvf_play::coop_social::Social>>,
        Option<ResMut<nvf_play::coop_audio::SharedAudio>>,
        Option<ResMut<nvf_play::coop_tables::Tables>>,
    ),
) {
    let mut host = BridgeTakeEventsHost {
        fighters: &mut fighters,
        actor_world: actor_world.as_deref(),
    };
    coop::run_take_events(
        commands,
        (&time, &virt),
        &mut coop,
        corner.as_deref_mut(),
        &mut remote_hits,
        (
            sim.as_deref_mut(),
            script.as_deref_mut(),
            combat.as_deref(),
            phys.as_deref(),
        ),
        (&mut opened, &mut locked_out),
        (
            solo.as_deref(),
            knock.as_deref_mut(),
            creator.as_deref(),
            player.as_deref(),
        ),
        loc.as_deref(),
        (social.as_deref_mut(), audio.as_deref_mut(), tables.as_deref_mut()),
        &mut host,
    );
}

struct BridgeAreasHost<'a> {
    streamer: &'a mut Streamer,
    residents: Option<&'a mut Residents>,
}

impl AreasHost<WorldData> for BridgeAreasHost<'_> {
    fn guest_arrives(&mut self, player: u8, area: fnv_ai::LoadedArea, others: Vec<fnv_ai::LoadedArea>) {
        if let Some(residents) = self.residents.as_deref_mut() {
            residents.guest_arrives(player, area, others);
        }
    }
    fn interior(&self) -> Option<u32> {
        self.streamer.interior
    }
    fn is_loaded(&self, cell: (i32, i32)) -> bool {
        self.streamer.loaded.contains_key(&cell)
    }
    fn coop_areas(&self) -> &[fnv_ai::LoadedArea] {
        &self.streamer.coop_areas
    }
    fn set_coop_areas(&mut self, areas: Vec<fnv_ai::LoadedArea>) {
        self.streamer.coop_areas = areas;
    }
    fn clear_coop_areas(&mut self) {
        self.streamer.coop_areas.clear();
    }
    fn simulated_undrawn(&self, world: &WorldData) -> Vec<(u32, u32, Space, [f32; 3], f32, bool)> {
        self.residents.as_deref()
            .map(|r| r.simulated_undrawn(world, self.streamer))
            .unwrap_or_default()
    }
    fn ai_seconds(&self) -> f64 {
        self.residents.as_deref().map_or(0.0, |r| r.ai_seconds)
    }
}

#[allow(clippy::type_complexity)]
fn bridge_coop_areas(
    time: Res<Time>,
    mut coop: ResMut<Coop>,
    mut streamer: ResMut<Streamer>,
    (mut script, mut residents, world, loc): (
        Option<ResMut<nvf_play::script::ScriptState>>,
        Option<ResMut<Residents>>,
        Option<Res<WorldData>>,
        Option<Res<Location>>,
    ),
) {
    let mut host = BridgeAreasHost {
        streamer: &mut streamer,
        residents: residents.as_deref_mut(),
    };
    coop::areas::run_coop_areas(
        &time,
        &mut coop,
        script.as_deref_mut(),
        world.as_deref(),
        loc.as_deref(),
        &mut host,
    );
}

struct BridgeFarCombatHost<'a> {
    streamer: &'a Streamer,
    residents: Option<&'a Residents>,
}

impl FarCombatHost<WorldData> for BridgeFarCombatHost<'_> {
    fn has_residents(&self) -> bool {
        self.residents.is_some()
    }
    fn simulated_undrawn(&self, world: &WorldData) -> Vec<(u32, u32, Space, [f32; 3], f32, bool)> {
        self.residents
            .map(|r| r.simulated_undrawn(world, self.streamer))
            .unwrap_or_default()
    }
    fn land_height(&self, world: &WorldData, ws: u32, x: f32, y: f32) -> Option<f32> {
        let residents = self.residents?;
        crate::actor_feet::land_height_in(&residents.land, world, ws, x, y)
    }
}

#[allow(clippy::type_complexity)]
fn bridge_far_fights(
    time: Res<Time>,
    mut coop: ResMut<Coop>,
    streamer: Res<Streamer>,
    (mut script, residents, world, sim): (
        Option<ResMut<nvf_play::script::ScriptState>>,
        Option<Res<Residents>>,
        Option<Res<WorldData>>,
        Option<Res<nvf_play::sim::SimState>>,
    ),
    (combat, mut stats): (Option<Res<Combat>>, ResMut<CombatStats>),
) {
    let host = BridgeFarCombatHost {
        streamer: &streamer,
        residents: residents.as_deref(),
    };
    coop::far_combat::run_far_fights(
        &time,
        &mut coop,
        script.as_deref_mut(),
        world.as_deref(),
        sim.as_deref(),
        combat.as_deref(),
        &mut stats,
        &host,
    );
}

type ShareActorsQuery<'w, 's> = Query<
    'w,
    's,
    (
        &'static RefVisual,
        &'static Transform,
        Option<&'static Locomotion>,
        Option<&'static WeaponHold>,
        Has<Dying>,
        &'static InheritedVisibility,
        Option<&'static crate::furniture::OnFurniture>,
        Option<&'static crate::outfits::Dressed>,
        Option<&'static crate::creature_stance::CreatureStance>,
    ),
    (With<ActorRig>, Without<Puppet>),
>;

struct BridgeShareNpcsHost<'qw, 'qs, 'mw, 'ms, 'a> {
    actors: &'a ShareActorsQuery<'qw, 'qs>,
    fighters: &'a Fighters,
    times: Option<&'a mut AttackTimes>,
    attacks: &'a mut MessageReader<'mw, 'ms, PlayAttack>,
    actor_world: Option<&'a ActorWorld>,
    residents: Option<&'a Residents>,
    streamer: &'a Streamer,
}

impl FightersRead for BridgeShareNpcsHost<'_, '_, '_, '_, '_> {
    fn pitch(&self, actor: u32) -> Option<f32> {
        self.fighters.pitch(actor)
    }
    fn sights(&self, actor: u32) -> bool {
        self.fighters.sights(actor)
    }
    fn weapon(&self, actor: u32) -> Option<FormId> {
        self.fighters.weapon(actor)
    }
    fn blocking(&self, actor: u32) -> bool {
        self.fighters.blocking(actor)
    }
    fn block_hits(&self, actor: u32) -> u8 {
        self.fighters.block_hits(actor)
    }
}

impl ShareNpcsHost<WorldData> for BridgeShareNpcsHost<'_, '_, '_, '_, '_> {
    fn clear_non_host_attacks(&mut self) {
        self.attacks.clear();
        if let Some(t) = self.times.as_deref_mut().filter(|t| t.begun.is_some()) {
            t.begun = None;
        }
    }
    fn take_host_attacks(&mut self) -> (Vec<CoopPlayAttack>, Vec<(CoopPlayAttack, u8)>) {
        let new_attacks = self.attacks.read().copied().map(from_host_attack).collect();
        let new_turns = self
            .times
            .as_deref_mut()
            .map(|t| {
                std::mem::take(t.begun.get_or_insert_default())
                    .into_iter()
                    .map(|(a, turn)| (from_host_attack(a), turn))
                    .collect()
            })
            .unwrap_or_default();
        (new_attacks, new_turns)
    }
    fn has_coop_areas(&self) -> bool {
        !self.streamer.coop_areas.is_empty()
    }
    fn simulated_poses(&self, world: &WorldData) -> Vec<(u32, u32, Space, [f32; 3], f32, bool)> {
        self.residents
            .map(|res| res.simulated_poses(world, self.streamer, |_, _, _| true))
            .unwrap_or_default()
    }
    fn in_cells(&self, world: &WorldData, space: Space, feet: [f32; 3]) -> bool {
        crate::residents::in_cells(world, self.streamer, space, feet)
    }
    fn rolls(&self) -> HashMap<u32, u32> {
        self.actor_world
            .and_then(|w| w.rolls.lock().ok().map(|r| r.clone()))
            .unwrap_or_default()
    }
    fn level(&self, reference: u32) -> fnv_sim::zones::LevelAt {
        self.actor_world
            .map_or(fnv_sim::zones::LevelAt::plain(0), |w| w.level(reference))
    }
    fn being_put_on(&self) -> HashMap<u32, u32> {
        self.residents.map(|res| res.being_put_on()).unwrap_or_default()
    }
    fn walker_of(&self, reference: u32) -> Option<(Space, [f32; 3], f32)> {
        self.residents.and_then(|res| res.walker_of(reference))
    }
    fn furniture_of(&self, reference: u32) -> Option<u32> {
        self.residents.and_then(|res| res.furniture_of(reference))
    }
    fn for_each_drawn_actor(&self, f: &mut dyn FnMut(DrawnActorView)) {
        for (v, t, lo, hold, dying, seen, on, dressed, stance) in self.actors {
            f(DrawnActorView {
                reference: v.0,
                translation: t.translation,
                heading: tr_heading(t),
                moving: lo.is_some_and(|l| l.velocity[0].hypot(l.velocity[1]) > 1.0),
                weapon_drawn: hold.is_some_and(|h| h.drawn),
                stance_drawn: stance.is_some_and(|s| s.drawn),
                sneaking: lo.is_some_and(|l| l.sneaking),
                swimming: lo.is_some_and(|l| l.swimming),
                in_air: lo.is_some_and(|l| l.in_air),
                limping: lo.is_some_and(|l| l.limping),
                dying,
                visible: seen.get(),
                furniture: on.map(|o| (o.furniture(), o.seated(), o.leaving())),
                dressed_weapon: dressed.and_then(|d| d.weapon),
            });
        }
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn bridge_share_npcs(
    mut coop: ResMut<Coop>,
    actors: ShareActorsQuery,
    (fighters, mut times): (Res<Fighters>, Option<ResMut<AttackTimes>>),
    mut attacks: MessageReader<PlayAttack>,
    locals: (Local<usize>, Local<HashMap<u32, [f32; 3]>>),
    (mut sim, actor_world, time, combat): (
        Option<ResMut<nvf_play::sim::SimState>>,
        Option<Res<ActorWorld>>,
        Res<Time>,
        Option<Res<Combat>>,
    ),
    (residents, streamer, world, mut script): (
        Option<Res<Residents>>,
        Res<Streamer>,
        Option<Res<WorldData>>,
        Option<ResMut<nvf_play::script::ScriptState>>,
    ),
) {
    let mut host = BridgeShareNpcsHost {
        actors: &actors,
        fighters: &fighters,
        times: times.as_deref_mut(),
        attacks: &mut attacks,
        actor_world: actor_world.as_deref(),
        residents: residents.as_deref(),
        streamer: &streamer,
    };
    coop::run_share_npcs(
        &mut coop,
        locals,
        (sim.as_deref_mut(), &time, combat.as_deref()),
        (world.as_deref(), script.as_deref_mut()),
        &mut host,
    );
}

struct BridgeReplicateHost<'w, 's, 'a> {
    commands: Commands<'w, 's>,
    actor_world: Option<&'a ActorWorld>,
    residents: Option<&'a mut Residents>,
    nav: Option<&'a NavState>,
}

impl ReplicateHost for BridgeReplicateHost<'_, '_, '_> {
    fn nav_graph(&self) -> Option<&fnv_nav::NavGraph> {
        self.nav.map(|n| n.graph.as_ref())
    }
    fn rolls(&self) -> HashMap<u32, u32> {
        self.actor_world
            .and_then(|w| w.rolls.lock().ok().map(|m| m.clone()))
            .unwrap_or_default()
    }
    fn level(&self, reference: u32) -> fnv_sim::zones::LevelAt {
        self.actor_world
            .map_or(fnv_sim::zones::LevelAt::plain(0), |w| w.level(reference))
    }
    fn redraw(&mut self, reference: u32) {
        if let Some(res) = self.residents.as_deref_mut() {
            res.redraw(&mut self.commands, reference);
        }
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn bridge_replicate(
    commands: Commands,
    time: Res<Time>,
    mut coop: ResMut<Coop>,
    (mut sim, mut script, actor_world, mut residents): (
        Option<ResMut<nvf_play::sim::SimState>>,
        Option<ResMut<nvf_play::script::ScriptState>>,
        Option<Res<ActorWorld>>,
        Option<ResMut<Residents>>,
    ),
    loc: Option<Res<Location>>,
    player: Option<Res<Player>>,
    (grab, mut phys, mut repose, mut changed): (
        Option<Res<nvf_play::grab::GrabState>>,
        Option<ResMut<nvf_play::phys::PhysState>>,
        MessageWriter<nvf_play::RefRepose>,
        MessageWriter<nvf_play::RefChanged>,
    ),
    (solo, nav): (Option<Res<nvf_play::save::SoloBase>>, Option<Res<NavState>>),
) {
    let mut host = BridgeReplicateHost {
        commands,
        actor_world: actor_world.as_deref(),
        residents: residents.as_deref_mut(),
        nav: nav.as_deref(),
    };
    coop::replication::run_replicate(
        &time,
        &mut coop,
        sim.as_deref_mut(),
        script.as_deref_mut(),
        loc.as_deref(),
        player.as_deref(),
        grab.as_deref(),
        phys.as_deref_mut(),
        &mut repose,
        &mut changed,
        solo.as_deref(),
        &mut host,
    );
}

struct BridgeFollowLooksHost<'w, 's, 'a> {
    commands: Commands<'w, 's>,
    actor_world: Option<&'a ActorWorld>,
    residents: Option<&'a mut Residents>,
}

impl FollowLooksHost for BridgeFollowLooksHost<'_, '_, '_> {
    fn has_actor_world(&self) -> bool {
        self.actor_world.is_some()
    }
    fn resolve_summary(&self, base: u32, reference: u32) -> Option<seams::ResolvedLookSummary> {
        self.actor_world?
            .resolve(base, reference)
            .ok()
            .map(|a| (a.npc, a.female, a.race, a.worn))
    }
    fn level(&self, reference: u32) -> fnv_sim::zones::LevelAt {
        self.actor_world
            .map_or(fnv_sim::zones::LevelAt::plain(0), |w| w.level(reference))
    }
    fn set_level(&self, reference: u32, level: fnv_sim::zones::LevelAt) {
        if let Some(aw) = self.actor_world {
            if let Ok(mut l) = aw.levels.lock() {
                l.insert(reference, level);
            }
        }
    }
    fn rolls(&self, reference: u32) -> u32 {
        self.actor_world
            .and_then(|aw| aw.rolls.lock().ok().map(|m| m.get(&reference).copied().unwrap_or(0)))
            .unwrap_or(0)
    }
    fn set_rolls(&self, reference: u32, rolls: u32) {
        if let Some(aw) = self.actor_world {
            if let Ok(mut m) = aw.rolls.lock() {
                m.insert(reference, rolls);
            }
        }
    }
    fn redraw(&mut self, reference: u32) -> bool {
        self.residents
            .as_deref_mut()
            .is_some_and(|res| res.redraw(&mut self.commands, reference))
    }
}

#[allow(clippy::type_complexity)]
fn bridge_follow_looks(
    commands: Commands,
    mut coop: ResMut<Coop>,
    (mut script, mut sim, actor_world, mut residents): (
        Option<ResMut<nvf_play::script::ScriptState>>,
        Option<ResMut<nvf_play::sim::SimState>>,
        Option<Res<ActorWorld>>,
        Option<ResMut<Residents>>,
    ),
    main_menu: Option<Res<nvf_play::main_menu::MainMenu>>,
    solo: Option<Res<nvf_play::save::SoloBase>>,
) {
    let mut host = BridgeFollowLooksHost {
        commands,
        actor_world: actor_world.as_deref(),
        residents: residents.as_deref_mut(),
    };
    coop::run_follow_looks(
        &mut coop,
        (script.as_deref_mut(), sim.as_deref_mut()),
        main_menu.as_deref(),
        solo.as_deref(),
        &mut host,
    );
}

type FollowActorsQuery<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static RefVisual,
        Option<&'static mut WeaponHold>,
        Option<&'static mut Locomotion>,
        Has<Remote>,
        Has<Dying>,
        &'static Transform,
    ),
    (With<ActorRig>, Without<Puppet>),
>;

struct BridgeFollowNpcsHost<'cw, 'cs, 'qw, 'qs, 'mw, 'a> {
    commands: Commands<'cw, 'cs>,
    residents: Option<&'a mut Residents>,
    actors: &'a mut FollowActorsQuery<'qw, 'qs>,
    fighters: &'a mut Fighters,
    actor_world: Option<&'a ActorWorld>,
    attacks: &'a mut MessageWriter<'mw, PlayAttack>,
}

impl FollowNpcsHost for BridgeFollowNpcsHost<'_, '_, '_, '_, '_, '_> {
    fn has_walker(&self, id: u32) -> bool {
        self.residents.as_deref().is_some_and(|res| res.walker_of(id).is_some())
    }
    fn clear_guest_state(&mut self) {
        if let Some(r) = self.residents.as_deref_mut() {
            r.remote = None;
        }
        for (e, v, _, _, marked, _, _) in self.actors.iter_mut() {
            if marked {
                self.commands.entity(e).remove::<Remote>();
                self.fighters.set_puppet(v.0, None);
            }
        }
    }
    fn drawn_positions(&self) -> Vec<(u32, [f32; 3])> {
        self.actors
            .iter()
            .map(|(_, v, _, _, _, _, t)| (v.0, t.translation.to_array()))
            .collect()
    }
    fn drawn_translation(&self, reference: u32) -> Option<Vec3> {
        self.actors
            .iter()
            .find(|(_, v, ..)| v.0 == reference)
            .map(|(_, _, _, _, _, _, t)| t.translation)
    }
    fn furniture_of(&self, reference: u32) -> Option<u32> {
        self.residents.as_deref().and_then(|res| res.furniture_of(reference))
    }
    fn top_speed(&self, reference: u32) -> Option<f32> {
        self.residents.as_deref().and_then(|res| res.top_speed(reference))
    }
    fn set_remote(&mut self, poses: HashMap<u32, RemotePose>) {
        if let Some(r) = self.residents.as_deref_mut() {
            r.remote = Some(poses.into_iter().map(|(k, v)| (k, to_host_remote_pose(v))).collect());
        }
    }
    fn drive_actors(
        &mut self,
        f: &mut dyn FnMut(FollowBodyIn, Option<&fnv_actor::ActorForms>) -> FollowBodyOut,
    ) {
        let forms = self.actor_world.map(|aw| &aw.actors);
        for (e, v, hold, lo, marked, dying, _) in self.actors.iter_mut() {
            match f(
                FollowBodyIn {
                    reference: v.0,
                    marked,
                    dying,
                },
                forms,
            ) {
                FollowBodyOut::Skip => {}
                FollowBodyOut::ClearRemote => {
                    self.commands.entity(e).remove::<Remote>();
                    self.fighters.set_puppet(v.0, None);
                }
                FollowBodyOut::Drive {
                    ensure_remote,
                    drawn,
                    sneaking,
                    puppet_pose,
                    attacks,
                } => {
                    if ensure_remote {
                        self.commands.entity(e).insert(Remote);
                    }
                    if let Some(mut h) = hold {
                        if h.drawn != drawn {
                            h.drawn = drawn;
                        }
                    }
                    if let Some(mut lo) = lo {
                        lo.set_sneaking(sneaking);
                        if !lo.blend.set_off_at_once {
                            lo.blend.set_off_at_once = true;
                        }
                    }
                    self.fighters
                        .set_puppet(v.0, puppet_pose.map(to_host_puppet_pose));
                    for atk in attacks {
                        self.attacks.write(to_host_attack(atk));
                    }
                }
            }
        }
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn bridge_follow_npcs(
    commands: Commands,
    time: Res<Time>,
    mut coop: ResMut<Coop>,
    (mut residents, mut stats, mut script): (
        Option<ResMut<Residents>>,
        ResMut<CombatStats>,
        Option<ResMut<nvf_play::script::ScriptState>>,
    ),
    mut actors: FollowActorsQuery,
    mut fighters: ResMut<Fighters>,
    actor_world: Option<Res<ActorWorld>>,
    (mut attacks, mut hits, mut fired, combat, mut changed): (
        MessageWriter<PlayAttack>,
        MessageWriter<ActorHit>,
        MessageWriter<nvf_play::combat::ShotFired>,
        Option<Res<Combat>>,
        MessageWriter<nvf_play::RefChanged>,
    ),
    main_menu: Option<Res<nvf_play::main_menu::MainMenu>>,
    locals: (Local<usize>, Local<HashMap<u32, f32>>),
    (sfx, listener, mut sounds, mut sim, loc, second): (
        Option<Res<Sfx>>,
        Option<Res<Player>>,
        MessageWriter<PlaySound>,
        Option<ResMut<nvf_play::sim::SimState>>,
        Option<Res<Location>>,
        Option<Res<SecondListener>>,
    ),
    solo: Option<Res<nvf_play::save::SoloBase>>,
    streamed_since: Local<Option<f32>>,
    arm: Option<Res<nvf_play::armwrestle_coop::ArmBodies>>,
) {
    let mut host = BridgeFollowNpcsHost {
        commands,
        residents: residents.as_deref_mut(),
        actors: &mut actors,
        fighters: &mut fighters,
        actor_world: actor_world.as_deref(),
        attacks: &mut attacks,
    };
    coop::run_follow_npcs(
        &time,
        &mut coop,
        (&mut stats, script.as_deref_mut()),
        (&mut hits, &mut fired, combat.as_deref(), &mut changed),
        main_menu.as_deref(),
        locals,
        (
            sfx.as_deref(),
            listener.as_deref(),
            &mut sounds,
            sim.as_deref_mut(),
            loc.as_deref(),
            second.as_deref(),
        ),
        solo.as_deref(),
        streamed_since,
        arm.as_deref(),
        &mut host,
    );
}

struct BridgeStandInsHost<'a>(Option<&'a ActorWorld>);
impl StandInsHost for BridgeStandInsHost<'_> {
    fn actor_forms(&self) -> Option<&fnv_actor::ActorForms> {
        self.0.map(|w| &w.actors)
    }
    fn move_look(&mut self, from: u32, to: u32) {
        if let Some(w) = self.0 {
            if let Ok(mut looks) = w.looks.lock() {
                if let Some(l) = looks.remove(&from) {
                    looks.insert(to, l);
                }
            }
        }
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn bridge_stand_ins(
    time: Res<Time>,
    mut coop: ResMut<Coop>,
    loc: Option<Res<Location>>,
    actor_world: Option<Res<ActorWorld>>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut hit_poses: Option<ResMut<nvf_play::hitvol::CoopHitPoses>>,
    (mut stats, main_menu, mut peer_actors, mut meltdown): (
        ResMut<CombatStats>,
        Option<Res<nvf_play::main_menu::MainMenu>>,
        Option<ResMut<nvf_play::coop_downed::CoopPeerActors>>,
        Option<ResMut<nvf_play::coop_downed::CoopMeltdown>>,
    ),
    mut combat: Option<ResMut<Combat>>,
    mut seat: Option<ResMut<nvf_play::coop_downed::CoopSeat>>,
) {
    let mut host = BridgeStandInsHost(actor_world.as_deref());
    coop::run_stand_ins(
        &time,
        &mut coop,
        loc.as_deref(),
        sim.as_deref_mut(),
        script.as_deref_mut(),
        hit_poses.as_deref_mut(),
        (
            &mut stats,
            main_menu.as_deref(),
            peer_actors.as_deref_mut(),
            meltdown.as_deref_mut(),
        ),
        combat.as_deref_mut(),
        seat.as_deref_mut(),
        &mut host,
    );
}

type DrawRootsQuery<'w, 's> = Query<'w, 's, (Entity, &'static RefVisual, &'static ChildOf)>;
type DrawHoldsQuery<'w, 's> = Query<'w, 's, &'static mut WeaponHold>;
type DrawDressedQuery<'w, 's> = Query<'w, 's, (Option<&'static PuppetEquipment>, Has<Puppet>)>;
type DrawActorsQuery<'w, 's> = Query<
    'w,
    's,
    (&'static mut Transform, Option<&'static mut Locomotion>),
    Without<crate::furniture::OnFurniture>,
>;
type LyingQuery<'w, 's> = Query<'w, 's, (), Or<(With<Dying>, With<Corpse>)>>;
type SeatsQuery<'w, 's> = Query<
    'w,
    's,
    (
        Has<crate::furniture::SitOn>,
        Has<crate::furniture::OnFurniture>,
        Has<crate::furniture::GetUp>,
    ),
>;

struct BridgeDrawHost<'cw, 'cs, 'mw, 'rw, 'rs, 'aw, 'acs, 'hw, 'hs, 'dw, 'ds, 'tw, 'lw, 'ls, 'sw, 'ss, 'a> {
    commands: Commands<'cw, 'cs>,
    actor_world: Option<&'a ActorWorld>,
    ahead: &'a mut crate::readahead::ReadAhead,
    stats: ActorStats,
    parts: &'a mut ActorParts,
    models: &'a mut ModelCtx<'mw>,
    roots: &'a DrawRootsQuery<'rw, 'rs>,
    actors: &'a mut DrawActorsQuery<'aw, 'acs>,
    holds: &'a mut DrawHoldsQuery<'hw, 'hs>,
    dressed: &'a DrawDressedQuery<'dw, 'ds>,
    fighters: &'a mut Fighters,
    attacks: &'a mut MessageWriter<'tw, PlayAttack>,
    lying: &'a LyingQuery<'lw, 'ls>,
    seats: &'a SeatsQuery<'sw, 'ss>,
}

impl DrawHost for BridgeDrawHost<'_, '_, '_, '_, '_, '_, '_, '_, '_, '_, '_, '_, '_, '_, '_, '_, '_> {
    fn actor_forms(&self) -> Option<&fnv_actor::ActorForms> {
        self.actor_world.map(|w| &w.actors)
    }
    fn root_exists(&self, e: Entity) -> bool {
        self.roots.get(e).is_ok()
    }
    fn despawn_bodies(
        &mut self,
        world_root: Entity,
        keep: &HashMap<u32, Option<Entity>>,
    ) -> HashSet<Entity> {
        coop::despawn_bodies(&mut self.commands, self.roots, world_root, keep)
    }
    fn is_lying(&self, e: Entity) -> bool {
        self.lying.contains(e)
    }
    fn seat_state(&self, e: Entity) -> Option<(bool, bool, bool)> {
        self.seats.get(e).ok()
    }
    fn insert_get_up(&mut self, e: Entity) {
        self.commands.entity(e).insert(crate::furniture::GetUp);
    }
    fn insert_sit_on(&mut self, e: Entity, furniture: u32) {
        self.commands.entity(e).insert(crate::furniture::SitOn {
            furniture,
            stay: None,
            at_once: false,
        });
    }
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
    ) -> Result<(), &'static str> {
        let host_who = Who {
            reference: who.reference,
            base: who.base,
            creature: who.creature,
            scale: who.scale,
            strafe: who.strafe,
            air: who.air,
            jumped: who.jumped,
            at_once: who.at_once,
            lying: false,
        };
        show_actor(
            &mut self.commands,
            world_root,
            visible,
            self.actor_world,
            sim,
            self.ahead,
            &mut self.stats,
            self.parts,
            self.models,
            self.roots,
            self.actors,
            host_who,
            (spawned, root),
            feet_yaw,
            moving,
            dt,
        )
    }
    fn set_puppet_velocity(&mut self, e: Entity, motion: Option<[f32; 2]>, yaw: f32) {
        if let Ok((t, Some(mut lo))) = self.actors.get_mut(e) {
            lo.velocity = motion
                .map_or([0.0; 2], |v| body_velocity(Vec2::from_array(v), yaw, t.scale.x.max(1e-3)));
        }
    }
    fn apply_puppet_gear(&mut self, e: Entity, gear: CoopEquipment) {
        let gear = Equipment {
            worn: gear.worn,
            weapon: gear.weapon,
            weapon_mods: gear.weapon_mods,
        };
        if let Ok((worn, marked)) = self.dressed.get(e) {
            if !marked {
                self.commands
                    .entity(e)
                    .insert((Puppet, crate::head_look::NoHeadLook));
            }
            if worn.is_none_or(|w| w.0 != gear) {
                self.commands.entity(e).insert(PuppetEquipment(gear));
            }
        }
    }
    fn set_puppet_drawn(&mut self, e: Entity, drawn: bool) {
        if let Ok(mut hold) = self.holds.get_mut(e) {
            if hold.drawn != drawn {
                hold.drawn = drawn;
            }
        }
    }
    fn set_puppet_sneaking(&mut self, e: Entity, sneaking: bool) {
        if let Ok((_, Some(mut lo))) = self.actors.get_mut(e) {
            lo.set_sneaking(sneaking);
        }
    }
    fn set_fighter_puppet(&mut self, reference: u32, pose: Option<PuppetPose>) {
        self.fighters
            .set_puppet(reference, pose.map(to_host_puppet_pose));
    }
    fn write_attack(&mut self, attack: CoopPlayAttack) {
        self.attacks.write(to_host_attack(attack));
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn bridge_draw(
    commands: Commands,
    time: Res<Time>,
    mut coop: ResMut<Coop>,
    loc: Option<Res<Location>>,
    actor_world: Option<Res<ActorWorld>>,
    mut ahead: ResMut<crate::readahead::ReadAhead>,
    sim: Option<Res<nvf_play::sim::SimState>>,
    mut parts: ResMut<ActorParts>,
    mut models: ModelCtx,
    root: Query<Entity, With<WorldRoot>>,
    roots: DrawRootsQuery,
    mut actors: DrawActorsQuery,
    mut holds: DrawHoldsQuery,
    dressed: DrawDressedQuery,
    (mut fighters, mut attacks, main_menu, mut shots, mut fired, combat): (
        ResMut<Fighters>,
        MessageWriter<PlayAttack>,
        Option<Res<nvf_play::main_menu::MainMenu>>,
        MessageWriter<PuppetShot>,
        MessageWriter<nvf_play::combat::ShotFired>,
        Option<Res<Combat>>,
    ),
    (sfx, listener, mut sounds, lying, seats, arm, second): (
        Option<Res<Sfx>>,
        Option<Res<Player>>,
        MessageWriter<PlaySound>,
        LyingQuery,
        SeatsQuery,
        Option<Res<nvf_play::armwrestle_coop::ArmBodies>>,
        Option<Res<SecondListener>>,
    ),
) {
    let world_root = root.single().ok();
    let mut host = BridgeDrawHost {
        commands,
        actor_world: actor_world.as_deref(),
        ahead: &mut ahead,
        stats: ActorStats::default(),
        parts: &mut parts,
        models: &mut models,
        roots: &roots,
        actors: &mut actors,
        holds: &mut holds,
        dressed: &dressed,
        fighters: &mut fighters,
        attacks: &mut attacks,
        lying: &lying,
        seats: &seats,
    };
    coop::run_draw(
        &time,
        &mut coop,
        loc.as_deref(),
        sim.as_deref(),
        world_root,
        (main_menu.as_deref(), &mut shots, &mut fired, combat.as_deref()),
        (
            sfx.as_deref(),
            listener.as_deref(),
            &mut sounds,
            arm.as_deref(),
            second.as_deref(),
        ),
        &mut host,
    );
}

struct BridgeOneBodyHost<'cw, 'cs, 'qw, 'qs, 'a> {
    commands: Commands<'cw, 'cs>,
    rigs: &'a Query<'qw, 'qs, (Entity, &'static ActorRig)>,
}

impl OneBodyHost for BridgeOneBodyHost<'_, '_, '_, '_, '_> {
    fn collect_rigs(&self, out: &mut Vec<(Entity, u32)>) {
        out.extend(self.rigs.iter().map(|(e, r)| (e, r.reference)));
    }
    fn despawn(&mut self, e: Entity) {
        self.commands.entity(e).try_despawn();
    }
}

fn bridge_one_body_each(
    commands: Commands,
    coop: Res<Coop>,
    main_menu: Option<Res<nvf_play::main_menu::MainMenu>>,
    rigs: Query<(Entity, &'static ActorRig)>,
) {
    let mut host = BridgeOneBodyHost {
        commands,
        rigs: &rigs,
    };
    coop::run_one_body_each(&coop, main_menu.as_deref(), &mut host);
}

type ReviveBody = (
    Entity,
    &'static RefVisual,
    &'static ActorRig,
    Option<&'static Locomotion>,
    &'static mut Transform,
    &'static GlobalTransform,
    Has<Corpse>,
);

struct BridgeReviveBodiesHost<'cw, 'cs, 'pw, 'ps, 'gw, 'gs, 'rw, 'rs, 'a> {
    commands: Commands<'cw, 'cs>,
    phys: Option<&'a mut nvf_play::phys::PhysState>,
    ragdolls: &'a mut Ragdolls,
    puppets: &'a mut Query<'pw, 'ps, ReviveBody, With<Puppet>>,
    globals: &'a Query<'gw, 'gs, &'static GlobalTransform>,
    parents: &'a Query<'rw, 'rs, &'static ChildOf>,
}

impl ReviveBodiesHost for BridgeReviveBodiesHost<'_, '_, '_, '_, '_, '_, '_, '_, '_> {
    fn has_puppet(&self, e: Entity) -> bool {
        self.puppets.get(e).is_ok()
    }
    fn pelvis_game(&self, e: Entity) -> Option<[f32; 3]> {
        let (_, _, rig, ..) = self.puppets.get(e).ok()?;
        crate::knockouts::bone(rig, self.globals, "Bip01 Pelvis").map(nvf_play::space::to_game)
    }
    fn start_getup(&mut self, e: Entity, feet_yaw: Option<([f32; 3], f32)>) -> GetupStartResult {
        let Ok((_, v, rig, lo, mut t, _, corpse)) = self.puppets.get_mut(e) else {
            return GetupStartResult::NotReady;
        };
        let lying = crate::knockouts::pelvis_head(rig, self.globals);
        let side = usize::from(crate::knockouts::face_up(rig, self.globals) == Some(false));
        let clip: Option<Arc<_>> =
            lo.and_then(|lo| lo.set.getup[side].clone().or_else(|| lo.set.getup[1 - side].clone()));
        let (Some(clip), Some((pelvis, head)), true) = (clip, lying, corpse) else {
            return if !corpse {
                GetupStartResult::NoCorpse
            } else {
                GetupStartResult::NotReady
            };
        };
        if let Some(ph) = self.phys.as_deref_mut() {
            ph.world.remove_ragdoll(v.0);
        }
        self.ragdolls.rest.remove(&v.0);
        self.commands.entity(e).remove::<Corpse>();
        if let Some((feet, yaw)) = feet_yaw {
            t.translation = Vec3::from_array(feet);
            t.rotation = Quat::from_rotation_z(-yaw);
        }
        let length = clip.clip.length();
        let clip_name = clip.clip.name.clone();
        self.commands.entity(e).insert(Dying {
            clip: Some(clip),
            t: 0.0,
        });
        GetupStartResult::Started {
            pelvis,
            head,
            length,
            side,
            clip_name,
        }
    }
    fn align_getup(&mut self, e: Entity, pelvis: Vec3, head: Vec3) -> Option<(Quat, Vec3, f32, f32)> {
        let Ok((_, _, rig, _, mut t, gt, _)) = self.puppets.get_mut(e) else {
            return None;
        };
        let (pl, hd) = crate::knockouts::pelvis_head(rig, self.globals)?;
        let flat = |v: Vec3| Vec2::new(v.x, v.z);
        let (want, got) = (flat(head - pelvis), flat(hd - pl));
        if want.length() <= 1.0 || got.length() <= 1.0 {
            return None;
        }
        let angle = got.angle_to(want);
        let spin = Quat::from_rotation_y(-angle);
        let origin = gt.translation();
        let moved = origin + spin * (pl - origin);
        let shift = Vec3::new(pelvis.x - moved.x, 0.0, pelvis.z - moved.z);
        let to_local = self
            .parents
            .get(e)
            .ok()
            .and_then(|c| self.globals.get(c.parent()).ok())
            .map_or(bevy::math::Affine3A::IDENTITY, |g| g.affine().inverse());
        let axis = to_local.transform_vector3(Vec3::Y).normalize_or(Vec3::Z);
        let turn = Quat::from_axis_angle(axis, -angle);
        let shift_local = to_local.transform_vector3(shift);
        t.rotation = (turn * t.rotation).normalize();
        t.translation += shift_local;
        Some((turn, shift_local, angle.to_degrees(), shift.length()))
    }
    fn pose_rising(&mut self, e: Entity, rotation: Quat, translation: Vec3) {
        if let Ok((_, _, _, _, mut t, _, _)) = self.puppets.get_mut(e) {
            t.rotation = rotation;
            t.translation = translation;
        }
    }
    fn finish_getup(&mut self, e: Entity) {
        self.commands.entity(e).remove::<Dying>();
    }
}

#[allow(clippy::too_many_arguments)]
fn bridge_revive_bodies(
    commands: Commands,
    time: Res<Time>,
    mut coop: ResMut<Coop>,
    mut phys: Option<ResMut<nvf_play::phys::PhysState>>,
    mut ragdolls: ResMut<Ragdolls>,
    mut puppets: Query<ReviveBody, With<Puppet>>,
    globals: Query<&'static GlobalTransform>,
    parents: Query<&'static ChildOf>,
) {
    let mut host = BridgeReviveBodiesHost {
        commands,
        phys: phys.as_deref_mut(),
        ragdolls: &mut ragdolls,
        puppets: &mut puppets,
        globals: &globals,
        parents: &parents,
    };
    coop::revive::run_bodies(&time, &mut coop, &mut host);
}

struct BridgeReactionsInHost<'w, 's, 'a>(&'a Query<'w, 's, &'static RefVisual, With<Locomotion>>);
impl ReactionsInHost for BridgeReactionsInHost<'_, '_, '_> {
    fn locomotion_refs(&self) -> HashSet<u32> {
        self.0.iter().map(|b| b.0).collect()
    }
}

fn bridge_reactions_in(
    time: Res<Time>,
    mut coop: ResMut<Coop>,
    bodies: Query<&'static RefVisual, With<Locomotion>>,
    mut out: MessageWriter<ForcedHitReaction>,
) {
    coop::acts::run_reactions_in(&time, &mut coop, &BridgeReactionsInHost(&bodies), &mut out);
}

struct BridgeCorpsesOutHost<'a>(&'a Ragdolls);
impl CorpsesOutHost for BridgeCorpsesOutHost<'_> {
    fn for_each_resting(&self, f: &mut dyn FnMut(u32, &[Option<fnv_collide::Iso>])) {
        for (&id, rest) in self
            .0
            .rest
            .iter()
            .filter(|(id, _)| !self.0.falling.contains(id))
        {
            f(id, rest);
        }
    }
    fn is_resting(&self, id: u32) -> bool {
        self.0.rest.contains_key(&id) && !self.0.falling.contains(&id)
    }
}

fn bridge_corpses_out(
    mut coop: ResMut<Coop>,
    ragdolls: Res<Ragdolls>,
    time: Res<Time>,
    mut last: Local<f32>,
) {
    coop::replication::run_corpses_out(&mut coop, &BridgeCorpsesOutHost(&ragdolls), &time, &mut last);
}

struct BridgeCorpsesInHost<'w, 's, 'a> {
    ragdolls: &'a mut Ragdolls,
    phys: Option<&'a mut nvf_play::phys::PhysState>,
    corpses: &'a mut Query<'w, 's, (&'static ActorRig, &'static mut Corpse)>,
}

impl CorpsesInHost for BridgeCorpsesInHost<'_, '_, '_> {
    fn apply_pose(&mut self, id: u32, pose: Vec<Option<fnv_collide::Iso>>) {
        let drawn = self.corpses.iter_mut().find(|(rig, _)| rig.reference == id);
        if let Some((_, mut c)) = drawn {
            if c.fell_here {
                return;
            }
            if c.body_bones().len() != pose.len() {
                warn!(
                    "replication: the host's body {id:#010X} has {} ragdoll bodies, {} here: its pose is not used",
                    pose.len(),
                    c.body_bones().len()
                );
                return;
            }
            if c.live {
                if let Some(p) = self.phys.as_deref_mut() {
                    p.world.remove_ragdoll(id);
                }
                c.live = false;
            }
        }
        if self.ragdolls.rest.get(&id) == Some(&pose) {
            return;
        }
        let at = pose.iter().flatten().next().map(|i| i.translation).unwrap_or_default();
        info!(
            "replication: the host's body {id:#010X} lies at rest at ({:.0}, {:.0}, {:.0}): laid down here in its pose",
            at[0], at[1], at[2]
        );
        self.ragdolls.rest.insert(id, pose);
        self.ragdolls.falling.remove(&id);
    }
}

fn bridge_corpses_in(
    mut coop: ResMut<Coop>,
    mut ragdolls: ResMut<Ragdolls>,
    mut phys: Option<ResMut<nvf_play::phys::PhysState>>,
    mut corpses: Query<(&'static ActorRig, &'static mut Corpse)>,
) {
    let mut host = BridgeCorpsesInHost {
        ragdolls: &mut ragdolls,
        phys: phys.as_deref_mut(),
        corpses: &mut corpses,
    };
    coop::replication::run_corpses_in(&mut coop, &mut host);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// A game started with no arguments (a shortcut) has `--play` only on
    /// its acted-on line; player 2's line must parse either way [design: `--menu` without `--play` refused].
    #[test]
    fn player_2s_command_line_parses_however_player_1_started() {
        use clap::Parser;
        connect();
        let half = (IVec2::new(0, 720), UVec2::new(2560, 720));
        let dir = Path::new(r"C:\home\split");
        let parses = |line: Vec<String>| {
            let args = crate::split::p2_args(&line, dir, half);
            let full: Vec<String> = std::iter::once("nvforever".to_string())
                .chain(args.iter().cloned())
                .collect();
            crate::Args::try_parse_from(&full)
                .map(|_| args)
                .map_err(|e| e.to_string())
        };
        let owner = crate::with_default_mode(vec!["nvforever".into()])[1..].to_vec();
        for line in [
            vec![],
            owner,
            ["--play", "--load", "x.nvfsave", "--split", "--host", "47960"]
                .map(String::from)
                .to_vec(),
            ["--data", "D", "--play", "--menu"].map(String::from).to_vec(),
        ] {
            let args = parses(line.clone()).unwrap_or_else(|e| panic!("{line:?}: {e}"));
            assert_eq!(args.iter().filter(|a| *a == "--play").count(), 1, "{args:?}");
            assert_eq!(args.iter().filter(|a| *a == "--menu").count(), 1, "{args:?}");
            assert!(
                !args.iter().any(|a| a == "--load" || a == "--split" || a == "--host"),
                "{args:?}"
            );
        }
    }

    /// The legs take the guest's velocity in the body's own axes: a guest facing east who
    /// steps north steps to its left.
    #[test]
    fn a_stand_ins_velocity_is_in_its_bodys_axes() {
        let east = std::f32::consts::FRAC_PI_2;
        let v = crate::nav::body_velocity(Vec2::new(0.0, 100.0), 0.0, 1.0);
        assert!(v[0].abs() < 1e-3 && (v[1] - 100.0).abs() < 1e-3, "facing north, a step north is forward: {v:?}");
        let v = crate::nav::body_velocity(Vec2::new(100.0, 0.0), east, 1.0);
        assert!(v[0].abs() < 1e-3 && (v[1] - 100.0).abs() < 1e-3, "facing east, a step east is forward: {v:?}");
        let v = crate::nav::body_velocity(Vec2::new(0.0, 100.0), east, 2.0);
        assert!((v[0] + 50.0).abs() < 1e-3 && v[1].abs() < 1e-3, "facing east, a step north is to its left, at its own scale: {v:?}");
    }

    #[test]
    fn an_actor_under_the_land_is_put_on_it() {
        use crate::actor_feet::{on_the_land, BELOW_LAND};
        assert_eq!(on_the_land([1.0, 2.0, -500.0], Some(-100.0)), [1.0, 2.0, -100.0]);
        // Within the land mesh's error, or above it (swimming, on a rock): left.
        assert_eq!(on_the_land([1.0, 2.0, -100.0 - BELOW_LAND + 1.0], Some(-100.0))[2], -100.0 - BELOW_LAND + 1.0);
        assert_eq!(on_the_land([1.0, 2.0, 50.0], Some(-100.0))[2], 50.0);
        assert_eq!(on_the_land([1.0, 2.0, -500.0], None)[2], -500.0);
    }
}
