//! Thin host bridge connecting `nvforever` resources, components, and schedules to
//! `nvf-codemod-host` without giving `nvf-codemod-host` any dependency on `nvforever`.

use bevy::core_pipeline::fullscreen_material::fullscreen_material_system;
use bevy::core_pipeline::Core3d;
use bevy::prelude::*;
use bevy::render::RenderApp;
use bevy_egui::EguiPrimaryContextPass;
use nvf_assets::bone_overrides::BoneOverrideSystems;
use nvf_codemod_host::seams::RenderSet;
use nvf_codemod_host::seams::{
    self, AttackMove, Host, HostSet, IsCorpse, NpcMotionInputs, PendingCodemodAi,
    PendingNavRemovals, PlayAttackEvent, PlayerBodySnapshot,
    PlayerThirdLayer as SeamPlayerThirdLayer, PreparedRigRagdoll, PreparedRigRagdolls,
    ReloadTiming, ReloadTimings, RenderHostSet, RigRagdoll, ToolPanelState, TransientNavGraph,
};
use nvf_codemod_host::{
    codemod_anim_ik, codemod_content, codemod_destruct, codemod_motion, codemod_rig,
    codemod_world_builder,
};
use nvf_play::codemod_p2a::Phase2aBridge;
use nvf_play::codemod_p3b::Phase3bBridge;
use nvf_play::codemod_p4a::{Phase4aBridge, PLAYER};
use nvf_play::Location;
use std::collections::HashSet;

/// Connect static host callbacks for `nvf-codemod-host` (safe to call multiple times).
pub fn connect() {
    seams::connect(Host {
        spawn_projectile_model: crate::shot_fx::spawn_model,
        wind: |world| {
            crate::wind_dust::game_wind_velocity(world.get_resource::<crate::sky::SkyState>()?)
        },
    });
}

fn on_corpse_inserted(ev: On<Insert<crate::ragdoll::Corpse>>, mut commands: Commands) {
    commands.entity(ev.event().entity).try_insert(IsCorpse);
}

fn on_corpse_removed(ev: On<Remove<crate::ragdoll::Corpse>>, mut commands: Commands) {
    commands.entity(ev.event().entity).try_remove::<IsCorpse>();
}

fn on_seam_player_third_layer_added(ev: On<Add<SeamPlayerThirdLayer>>, mut commands: Commands) {
    commands
        .entity(ev.event().entity)
        .try_insert(crate::player_body::PlayerThirdLayer);
}

fn sync_player_body_snapshot(
    body: Option<Res<crate::player_body::PlayerBody>>,
    combat: Option<Res<nvf_play::combat::Combat>>,
    mut out: ResMut<PlayerBodySnapshot>,
) {
    let Some(body) = body else {
        if out.third_rig.is_some()
            || out.aimed_lens_model.is_some()
            || out.first_person_weapon.is_some()
            || !out.worn.is_empty()
        {
            *out = PlayerBodySnapshot::default();
        }
        return;
    };
    let weapon = combat.as_deref().and_then(|c| c.player_weapon());
    let first_person_weapon = weapon.and_then(|w| {
        let model = body.held_model(w)?;
        Some((w, model, body.sighting_node(w)))
    });
    let aimed_lens_model = body.aimed_lens_model();
    let third_person_layer = body.third_person_layer();
    let worn = body.worn();
    let third_rig = body.third_rig();
    let first_rig = body.script_rig(true);
    out.third_rig = third_rig;
    out.third_person_root = body.third_person_root();
    out.first_rig = first_rig;
    out.first_person_drawn = body.first_person_drawn();
    out.first_person_sighting = body.first_person_mount("##SightingNode");
    out.first_person_sighting2 = body.first_person_mount("##SightingNode2");
    out.third_person_layer = third_person_layer;
    if out.worn != worn {
        out.worn.clear();
        out.worn.extend_from_slice(worn);
    }
    out.aimed_lens_model = aimed_lens_model;
    out.first_person_weapon = first_person_weapon;
}

fn sync_devtools_to_panel(
    state: Option<Res<ToolPanelState>>,
    panel: Option<ResMut<crate::tool_panel::ToolPanel>>,
) {
    let (Some(state), Some(mut panel)) = (state, panel) else {
        return;
    };
    if panel.is_devtools_open() != state.is_devtools_open() {
        panel.set_devtools_open(state.is_devtools_open());
    }
}

fn sync_panel_to_devtools(
    panel: Option<Res<crate::tool_panel::ToolPanel>>,
    state: Option<ResMut<ToolPanelState>>,
) {
    let (Some(panel), Some(mut state)) = (panel, state) else {
        return;
    };
    state.ready = panel.is_ready();
    state.other_open = panel.any_open() && !panel.is_devtools_open();
}

fn apply_codemod_ai_to_residents(
    pending: Option<ResMut<PendingCodemodAi>>,
    mut residents: Option<ResMut<crate::residents::Residents>>,
) {
    let Some(mut pending) = pending else {
        return;
    };
    if pending.sets.is_empty() && pending.clears.is_empty() {
        return;
    }
    let sets = std::mem::take(&mut pending.sets);
    let clears = std::mem::take(&mut pending.clears);
    if let Some(ref mut res) = residents {
        res.apply_codemod_ai(sets, clears);
    }
}

fn drain_nav_removals(
    mut pending: ResMut<PendingNavRemovals>,
    mut nav: Option<ResMut<crate::nav::NavState>>,
) {
    if pending.0.is_empty() {
        return;
    }
    let Some(graph) = nav.as_deref_mut().and_then(|n| n.graph_mut()) else {
        return;
    };
    for region_id in pending.0.drain(..) {
        graph.remove_runtime_region(region_id);
    }
}

fn lend_nav_for_anim_ik(
    nav: Option<Res<crate::nav::NavState>>,
    mut slot: ResMut<TransientNavGraph>,
) {
    slot.0 = nav.map(|n| std::sync::Arc::clone(&n.graph));
}

fn clear_nav_for_anim_ik(mut slot: ResMut<TransientNavGraph>) {
    slot.0 = None;
}

fn sync_combat_events_for_motion(
    mut attacks: MessageReader<crate::attack_anims::PlayAttack>,
    times: Option<Res<crate::attack_anims::AttackTimes>>,
    mut out_events: MessageWriter<PlayAttackEvent>,
    mut out_times: ResMut<ReloadTimings>,
) {
    if let Some(times) = times.filter(|t| t.is_changed()) {
        out_times.reloads.clear();
        for (&actor, &(weapon, ref timing)) in &times.reloads {
            out_times.reloads.insert(
                actor,
                (
                    weapon,
                    ReloadTiming {
                        reload_len: timing.reload_len,
                        reload_open_len: timing.reload_open_len,
                    },
                ),
            );
        }
    }
    for a in attacks.read() {
        use crate::attack_anims::Move;
        let kind = match a.kind {
            Move::Attack => AttackMove::Attack,
            Move::Reload => AttackMove::Reload,
            Move::ReloadRound => AttackMove::ReloadRound,
            Move::BlockHit => AttackMove::BlockHit,
            Move::Recoil => AttackMove::Recoil,
        };
        out_events.write(PlayAttackEvent {
            actor: a.actor,
            weapon: a.weapon,
            melee: a.melee,
            kind,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn sync_npc_motion_inputs(
    bridge: Option<Res<Phase4aBridge>>,
    holds: Query<(&crate::limbs::ActorRig, &crate::weapons::WeaponHold)>,
    turned: Query<(
        &crate::limbs::ActorRig,
        &Transform,
        Option<&crate::idles::ActorIdle>,
    )>,
    furniture: Option<Res<crate::furniture::Furnishings>>,
    mut out: ResMut<NpcMotionInputs>,
) {
    if !bridge.is_some_and(|b| b.has_claims()) {
        if out.active {
            out.active = false;
            out.headings.clear();
            out.feet.clear();
            out.busy.clear();
            out.weapons.clear();
        }
        return;
    }
    out.active = true;
    out.headings.clear();
    out.feet.clear();
    out.busy.clear();
    out.weapons.clear();
    for (rig, t, idle) in &turned {
        out.headings
            .push((rig.reference, crate::nav::tr_heading(t)));
        out.feet.push((rig.reference, t.translation.to_array()));
        if idle.is_some_and(|i| i.0.cur.is_some()) {
            out.busy.push(rig.reference);
        }
    }
    if let Some(f) = furniture.as_deref() {
        out.busy.extend(f.users_now());
    }
    for (rig, hold) in &holds {
        out.weapons
            .push((rig.reference, hold.stance.prefix.clone(), hold.drawn));
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn prepare_rig_ragdolls(
    bridge: Option<Res<Phase4aBridge>>,
    rigs_state: Option<Res<codemod_rig::PoweredRigs>>,
    ragdolls: Option<ResMut<crate::ragdoll::Ragdolls>>,
    data: Option<Res<nvf_assets::GameData>>,
    actor_world: Option<Res<crate::actors::ActorWorld>>,
    body: Option<Res<crate::player_body::PlayerBody>>,
    actors: Query<
        (
            Entity,
            &crate::limbs::ActorRig,
            Option<&crate::outfits::Dressed>,
            Has<crate::ragdoll::Corpse>,
        ),
        Without<nvf_play::DrawOnly>,
    >,
    player_corpse: Query<(), With<crate::ragdoll::Corpse>>,
    limbs: Query<&crate::limbs::LimbRig>,
    mut prepared: ResMut<PreparedRigRagdolls>,
) {
    let Some(bridge) = bridge.as_deref() else {
        return;
    };
    let wanted: HashSet<u32> = bridge.rig_actors().into_iter().collect();
    if wanted.is_empty() {
        prepared.entries.clear();
        return;
    }
    let (Some(mut ragdolls), Some(data)) = (ragdolls, data.as_deref()) else {
        return;
    };
    let rig_needs = |id: u32| rigs_state.as_deref().is_none_or(|r| r.needs_prepare(id));
    for (_, rig, dressed, corpse) in &actors {
        let id = rig.reference;
        if corpse || !wanted.contains(&id) || !rig_needs(id) || prepared.entries.contains_key(&id) {
            continue;
        }
        let worn = dressed.map(|d| d.worn.as_slice()).unwrap_or(&[]);
        let templates = crate::ragdoll::worn_templates(actor_world.as_deref(), worn);
        let built = ragdolls.corpse(data, rig, &templates).map(|c| {
            let parts = crate::ragdoll::body_parts(rig, &c, limbs.get(rig.nodes[0]).ok());
            PreparedRigRagdoll {
                ragdoll: RigRagdoll {
                    data: c.data.clone(),
                    bones: c.body_bones().to_vec(),
                    body_of: c.body_of.clone(),
                },
                parts,
            }
        });
        prepared.entries.insert(id, built);
    }
    if wanted.contains(&PLAYER) && rig_needs(PLAYER) && !prepared.entries.contains_key(&PLAYER) {
        if let Some((root, rig)) = body
            .as_deref()
            .and_then(crate::player_body::PlayerBody::third_rig)
        {
            if !player_corpse.contains(root) {
                let worn = body.as_deref().map(|b| b.worn()).unwrap_or(&[]);
                let templates = crate::ragdoll::worn_templates(actor_world.as_deref(), worn);
                let built = ragdolls.corpse(data, &rig, &templates).map(|c| {
                    let parts = crate::ragdoll::body_parts(&rig, &c, limbs.get(rig.nodes[0]).ok());
                    PreparedRigRagdoll {
                        ragdoll: RigRagdoll {
                            data: c.data.clone(),
                            bones: c.body_bones().to_vec(),
                            body_of: c.body_of.clone(),
                        },
                        parts,
                    }
                });
                prepared.entries.insert(PLAYER, built);
            }
        }
    }
    prepared.entries.retain(|id, _| wanted.contains(id));
}

/// Apply queued runtime navmesh region upserts/removals directly into `NavState::graph_mut()`.
///
/// Must run strictly after `nav::clear_phase2b_nav_graph`.
pub(crate) fn sync_runtime_navmesh_regions(
    budget: Option<Res<nvf_codemod_host::codemod_gltf::budget::AssetBudget>>,
    p3b: Option<Res<Phase3bBridge>>,
    p2a: Option<Res<Phase2aBridge>>,
    nav: Option<ResMut<crate::nav::NavState>>,
    world: Option<Res<crate::world::WorldData>>,
    location: Option<Res<Location>>,
    mut destruct_assets: Option<ResMut<codemod_destruct::CodemodDestructAssets>>,
) {
    let (Some(p3b), Some(mut nav)) = (p3b, nav) else {
        return;
    };
    if !p3b.has_pending_navmesh_ops() {
        return;
    }
    let Some(graph) = nav.graph_mut() else {
        return;
    };
    codemod_world_builder::apply_runtime_navmesh_regions(
        graph,
        budget.as_deref(),
        &p3b,
        p2a.as_deref(),
        world.as_deref().map(|w| w.world),
        location.as_deref(),
        destruct_assets.as_deref_mut(),
    );
}

pub struct CodemodBridgePlugin;

impl Plugin for CodemodBridgePlugin {
    fn build(&self, app: &mut App) {
        connect();
        app.init_resource::<PlayerBodySnapshot>()
            .init_resource::<ToolPanelState>()
            .init_resource::<ReloadTimings>()
            .init_resource::<NpcMotionInputs>()
            .init_resource::<PreparedRigRagdolls>()
            .init_resource::<TransientNavGraph>()
            .init_resource::<PendingNavRemovals>()
            .init_resource::<PendingCodemodAi>()
            .add_message::<PlayAttackEvent>()
            .add_observer(on_corpse_inserted)
            .add_observer(on_corpse_removed)
            .add_observer(on_seam_player_third_layer_added)
            .configure_sets(
                Update,
                RenderSet::ImageSpaceGrade.before(crate::imagespace::update_grade),
            )
            .configure_sets(
                Update,
                HostSet::ToolPanelAttach.before(crate::tool_panel::attach),
            )
            .configure_sets(
                PostUpdate,
                crate::nif_mirror::MirrorSystems.in_set(HostSet::MirrorSystems),
            )
            .configure_sets(
                EguiPrimaryContextPass,
                HostSet::ToolPanelDraw.after(crate::tool_panel::draw),
            )
            .add_systems(
                Update,
                (
                    sync_player_body_snapshot.after(nvf_play::player::BodySet),
                    sync_devtools_to_panel.in_set(HostSet::ToolPanelAttach),
                    apply_codemod_ai_to_residents.after(codemod_content::drive_codemod_content),
                    drain_nav_removals.after(codemod_destruct::spawn_and_sync_destructibles),
                    lend_nav_for_anim_ik
                        .after(sync_runtime_navmesh_regions)
                        .after(drain_nav_removals)
                        .before(codemod_anim_ik::drive_anim_ik_v04),
                    clear_nav_for_anim_ik.after(codemod_anim_ik::drive_anim_ik_v04),
                    sync_combat_events_for_motion
                        .before(codemod_motion::npc_combat_events)
                        .run_if(
                            resource_exists::<
                                bevy::ecs::message::Messages<crate::attack_anims::PlayAttack>,
                            >,
                        ),
                    sync_npc_motion_inputs.before(codemod_motion::npc_weapons),
                ),
            )
            .add_systems(
                EguiPrimaryContextPass,
                sync_panel_to_devtools.in_set(HostSet::ToolPanelDraw),
            )
            .add_systems(
                PostUpdate,
                sync_player_body_snapshot
                    .before(HostSet::MirrorSystems)
                    .before(BoneOverrideSystems::BeforeRecord)
                    .before(bevy::transform::TransformSystems::Propagate),
            )
            .add_systems(
                PostUpdate,
                prepare_rig_ragdolls
                    .after(bevy::transform::TransformSystems::Propagate)
                    .before(codemod_rig::drive_rigs),
            );

        if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
            render_app.configure_sets(
                Core3d,
                RenderHostSet::ImageSpacePostProcess
                    .after(fullscreen_material_system::<crate::imagespace::ImageSpaceGrade>),
            );
        }
    }
}

use crate::sky::SkyState;
use fnv_world::lighting::CellLighting;
use nvf_play::codemod_p2b::{Phase2bEventQueue, Phase2bHook};
use nvf_play::codemod_p3c::Phase3cBridge;

/// Observe effective sky weather at quantized game-minute boundaries without editing `sky.rs`.
pub(crate) fn observe_weather_tick(
    sky: Option<Res<SkyState>>,
    location: Option<Res<nvf_play::Location>>,
    queue: Option<ResMut<Phase2bEventQueue>>,
) {
    let (Some(sky), Some(mut queue)) = (sky, queue) else {
        return;
    };
    if !queue.wants(Phase2bHook::WeatherTick) {
        return;
    }
    let worldspace = location.as_deref().map_or(0, |l| l.world);
    let real_hour = sky.real_hour();
    let quantum = crate::codemod_anim::weather_clock_quantum(sky.clock_hours());
    queue.record_weather_quantum(
        worldspace,
        sky.weather.form_id,
        sky.prev.as_ref().map(|w| w.form_id),
        sky.fade,
        real_hour,
        quantum,
    );
}

pub(crate) fn surface_weather(
    bridge: Option<Res<Phase3cBridge>>,
    sky: Option<Res<crate::sky::SkyState>>,
    mut weather: ResMut<bevy::render::globals::SurfaceWeather>,
) {
    use nvf_play::codemods::host_api::phase2a::PrecipitationKind;
    let wet = bridge
        .as_deref()
        .filter(|_| sky.as_deref().is_none_or(|s| s.interior.is_none()))
        .map_or(0.0, Phase3cBridge::global_wetness);
    let rain = sky
        .as_deref()
        .filter(|s| s.interior.is_none() && wet > 0.0)
        .map_or(0.0, |s| {
            match s.codemod_override.as_deref().and_then(|o| o.precipitation) {
                Some(p) if p.kind == PrecipitationKind::Rain => p.density.clamp(0.0, 1.0),
                Some(_) => 0.0,
                None => f32::from(s.raining()),
            }
        });
    weather.0 = (wet * 65535.0).round() as u32 | (((rain * 65535.0).round() as u32) << 16);
}

pub(crate) fn sync_lighting(
    p4c: Option<Res<nvf_play::codemod_p4c_world::Phase4cWorldBridge>>,
    player: Option<Res<nvf_play::player::Player>>,
    mut sky: Option<ResMut<SkyState>>,
    mut saved_base: Local<Option<Option<CellLighting>>>,
) {
    let Some(p4c) = p4c else { return };
    let player_feet = player.as_deref().map_or([0.0; 3], |p| p.feet);
    // Blend active `LightingVolumeSpec`s into `SkyState::interior` with clean restore.
    if let Some(sky_mut) = sky.as_deref_mut() {
        if let Some(ov) = p4c.sample_lighting_override(player_feet) {
            let base = *saved_base.get_or_insert(sky_mut.interior);
            let seed = base.unwrap_or(CellLighting {
                ambient: [90, 90, 90],
                directional: [120, 120, 120],
                fog_color: [60, 60, 60],
                fog_near: 512.0,
                fog_far: 8192.0,
                directional_rotation_xy: 35,
                directional_rotation_z: 65,
                directional_fade: 1.0,
                fog_clip_dist: 8192.0,
                fog_power: 1.0,
            });
            let blended = codemod_world_builder::blend_lighting_override_into_cell(seed, ov);
            if sky_mut.interior != Some(blended) {
                sky_mut.set_interior(Some(blended));
            }
        } else if let Some(saved) = saved_base.take() {
            if sky_mut.interior != saved {
                sky_mut.set_interior(saved);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limbs::ActorRig;
    use crate::player_body::PlayerBody;
    use bevy::{ecs::system::RunSystemOnce, time::TimeUpdateStrategy, transform::TransformPlugin};
    use fnv_game::nif_blocks::{ModelView, SceneEdit};
    use fnv_sim::FormId;
    use nvf_assets::{
        actor::{spawn_actor, ActorCtx, ActorParts, LiveSkeleton, PartUse, PreparedSkeleton},
        bone_overrides::{BoneOverridePlugin, BoneOverrideSystems, BoneOverrides},
        model::ModelCtx,
    };
    use nvf_codemod_host::codemod_visual::{self, worn_model_extras, VisualActors, VisualRuntime};
    use nvf_play::{codemods::Launch, script::fixtures as codemod_save_fixture};
    use nvf_play::{
        control::{PlayerControl, Pov},
        hitvol::ActorParts as HitParts,
        script::ScriptState,
        space, PlayerCamera,
    };
    use std::sync::Arc;
    use std::time::Duration;

    const CAPE_COMPONENT: &[u8] =
        include_bytes!("../../../examples/codemods/cape/test-component.wasm");
    const CAPE_MANIFEST: &str = include_str!("../../../examples/codemods/cape/codemod.toml");
    const ANCHOR: &str = "Bip01 Spine2";

    #[test]
    fn hot_reload_asset_plugin_schedule_builds_with_and_without_devtools() {
        use crate::codemod_devtools::CodemodDevToolsConfig;
        use crate::codemod_gltf_prep::CodemodAssetPrepPlugin;
        use bevy::ecs::schedule::Schedules;
        use nvf_play::{sfx::SfxSet, PlaySet};

        for dev_mode in [false, true] {
            let mut app = App::new();
            app.configure_sets(
                Update,
                (PlaySet::Scripts, PlaySet::Ui, PlaySet::Sync, SfxSet).chain(),
            )
            .add_plugins((
                crate::register_codemod_asset_consumers,
                crate::codemod_world_builder::WorldBuilderPlugin,
                CodemodAssetPrepPlugin,
            ))
            .configure_sets(
                Update,
                RenderSet::ImageSpaceGrade.before(crate::imagespace::update_grade),
            )
            .add_systems(Update, crate::imagespace::update_grade.before(SfxSet));
            crate::register_codemod_devtools(
                &mut app,
                CodemodDevToolsConfig {
                    dev_mode,
                    ..default()
                },
            );
            let mut update = app
                .world_mut()
                .resource_mut::<Schedules>()
                .remove(Update)
                .unwrap();
            update
                .initialize(app.world_mut())
                .expect("asset Update schedule builds");
            if dev_mode {
                let names: Vec<_> = update
                    .systems()
                    .unwrap()
                    .map(|(_, s)| s.name().to_string())
                    .collect();
                let at = |name: &str| {
                    names
                        .iter()
                        .position(|n| n.ends_with(name))
                        .unwrap_or_else(|| panic!("missing {name}: {names:?}"))
                };
                let eviction = at("evict_reloaded_assets");
                assert!(at("poll_hot_reload_and_actions_system") < eviction);
                for consumer in [
                    "drive_vfx",
                    "drive_codemod_content",
                    "drive_codemod_projectiles",
                    "drive_vehicles",
                    "drive_asset_prep_pool",
                    "sync_world_builder_visuals",
                ] {
                    assert!(eviction < at(consumer), "{consumer} ran before eviction");
                }
            }
        }
    }

    fn cape_nif() -> Vec<u8> {
        const NONE: u32 = 0xFFFF_FFFF;
        const IDENTITY: [f32; 9] = [1., 0., 0., 0., 1., 0., 0., 0., 1.];
        const HANG: [f32; 3] = [0., -5., -15.];
        const STRINGS: [&str; 13] = [
            "Cape root",
            "Bip01 Spine2",
            "Cape1",
            "Cape2",
            "Cape3",
            "Cape4",
            "Cape mesh",
            "stiffness",
            "damping",
            "gravity",
            "material",
            "cloth",
            "segments",
        ];

        fn u32s(out: &mut Vec<u8>, values: &[u32]) {
            for &v in values {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        fn u16s(out: &mut Vec<u8>, values: &[u16]) {
            for &v in values {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        fn f32s(out: &mut Vec<u8>, values: &[f32]) {
            for &v in values {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        fn text(out: &mut Vec<u8>, value: &str) {
            u32s(out, &[value.len() as u32]);
            out.extend_from_slice(value.as_bytes());
        }
        fn av_object(name: u32, position: [f32; 3], extras: &[u32]) -> Vec<u8> {
            let mut out = Vec::new();
            u32s(&mut out, &[name, extras.len() as u32]);
            u32s(&mut out, extras);
            u32s(&mut out, &[NONE, 14]);
            f32s(&mut out, &position);
            f32s(&mut out, &IDENTITY);
            f32s(&mut out, &[1.0]);
            u32s(&mut out, &[0, NONE]);
            out
        }
        fn node(name: u32, children: &[u32], position: [f32; 3], extras: &[u32]) -> Vec<u8> {
            let mut out = av_object(name, position, extras);
            u32s(&mut out, &[children.len() as u32]);
            u32s(&mut out, children);
            u32s(&mut out, &[0]);
            out
        }
        fn geometry() -> Vec<u8> {
            let mut vertices = Vec::with_capacity(10);
            for row in 0..5 {
                for x in [-14.0_f32, 14.0] {
                    vertices.push([x, row as f32 * HANG[1], row as f32 * HANG[2]]);
                }
            }
            let n = vertices.len() as u16;
            let mut out = Vec::new();
            u32s(&mut out, &[0]);
            u16s(&mut out, &[n]);
            out.extend_from_slice(&[0, 0, 1]);
            for point in &vertices {
                f32s(&mut out, point);
            }
            u16s(&mut out, &[0]);
            out.push(1);
            for _ in 0..vertices.len() {
                f32s(&mut out, &[0.0, -1.0, 0.0]);
            }
            f32s(&mut out, &[0.0, -10.0, -30.0, 40.0]);
            out.push(1);
            for _ in 0..vertices.len() {
                f32s(&mut out, &[0.28, 0.07, 0.55, 1.0]);
            }
            u16s(&mut out, &[0]);
            u32s(&mut out, &[NONE]);
            u16s(&mut out, &[n - 2, 1, n]);
            out.push(1);
            for idx in 0..n {
                u16s(&mut out, &[idx]);
            }
            out
        }
        fn skin_data() -> Vec<u8> {
            fn push_transform(out: &mut Vec<u8>, row: i32) {
                f32s(out, &IDENTITY);
                f32s(
                    out,
                    &[
                        row as f32 * HANG[0],
                        row as f32 * HANG[1],
                        row as f32 * HANG[2],
                    ],
                );
                f32s(out, &[1.0]);
            }
            let mut out = Vec::new();
            push_transform(&mut out, 0);
            u32s(&mut out, &[5]);
            out.push(1);
            for row in 0..5_i32 {
                push_transform(&mut out, -row);
                f32s(&mut out, &[0.0, 0.0, 0.0, 15.0]);
                u16s(&mut out, &[2, (row * 2) as u16]);
                f32s(&mut out, &[1.0]);
                u16s(&mut out, &[(row * 2 + 1) as u16]);
                f32s(&mut out, &[1.0]);
            }
            out
        }
        fn float_extra(name: u32, value: f32) -> Vec<u8> {
            let mut out = Vec::new();
            u32s(&mut out, &[name]);
            f32s(&mut out, &[value]);
            out
        }
        fn u32_extra(a: u32, b: u32) -> Vec<u8> {
            let mut out = Vec::new();
            u32s(&mut out, &[a, b]);
            out
        }

        let mut tri_strips = av_object(6, [0.0; 3], &[]);
        u32s(&mut tri_strips, &[7, 8, 0, NONE]);
        tri_strips.push(0);
        let mut skin_inst = Vec::new();
        u32s(&mut skin_inst, &[9, NONE, 0, 5, 1, 2, 3, 4, 5]);

        let mut blocks: Vec<(&str, Vec<u8>)> = vec![
            ("NiNode", node(0, &[1, 6], [0.0; 3], &[10, 11, 12, 13, 14])),
            ("NiNode", node(1, &[2], [0.0; 3], &[])),
        ];
        for i in 2..6_u32 {
            let children: &[u32] = if i < 5 { &[i + 1] } else { &[] };
            blocks.push(("NiNode", node(i, children, HANG, &[])));
        }
        blocks.extend([
            ("NiTriStrips", tri_strips),
            ("NiTriStripsData", geometry()),
            ("NiSkinInstance", skin_inst),
            ("NiSkinData", skin_data()),
            ("NiFloatExtraData", float_extra(7, 0.75)),
            ("NiFloatExtraData", float_extra(8, 0.125)),
            ("NiFloatExtraData", float_extra(9, 368.0)),
            ("NiStringExtraData", u32_extra(10, 11)),
            ("NiIntegerExtraData", u32_extra(12, 4)),
        ]);

        let mut types: Vec<&str> = blocks.iter().map(|(kind, _)| *kind).collect();
        types.sort_unstable();
        types.dedup();

        let mut out = Vec::new();
        out.extend_from_slice(b"Gamebryo File Format, Version 20.2.0.7\n");
        u32s(&mut out, &[0x1402_0007]);
        out.push(1);
        u32s(&mut out, &[11, blocks.len() as u32, 34]);
        out.extend_from_slice(&[1, 0, 1, 0, 1, 0]);
        u16s(&mut out, &[types.len() as u16]);
        for kind in &types {
            text(&mut out, kind);
        }
        for (kind, _) in &blocks {
            let idx = types.iter().position(|t| t == kind).unwrap() as u16;
            u16s(&mut out, &[idx]);
        }
        for (_, payload) in &blocks {
            u32s(&mut out, &[payload.len() as u32]);
        }
        let max_len = STRINGS.iter().map(|s| s.len()).max().unwrap() as u32;
        u32s(&mut out, &[STRINGS.len() as u32, max_len]);
        for s in STRINGS {
            text(&mut out, s);
        }
        u32s(&mut out, &[0]);
        for (_, payload) in &blocks {
            out.extend_from_slice(payload);
        }
        u32s(&mut out, &[1, 0]);
        out
    }

    fn spawn_rig(
        mut commands: Commands,
        mut parts: ResMut<ActorParts>,
        mut models: ModelCtx,
    ) -> Entity {
        let mut ctx = ActorCtx {
            cache: &mut parts,
            models: &mut models,
        };
        let part = ctx
            .part("meshes/cape.nif")
            .expect("decode and prepare the synthetic cape");
        assert!(!part.shapes.is_empty());
        assert_eq!(part.extra_data.float_data(None, "gravity"), Some(368.0));
        let skel = Arc::new(PreparedSkeleton {
            names: vec![Some("Actor Root".into()), Some(ANCHOR.into())],
            parents: vec![None, Some(0)],
            locals: vec![Transform::IDENTITY, Transform::from_xyz(0., 0., 90.)],
            by_name: [(ANCHOR.into(), 1)].into(),
            ..default()
        });
        let root = commands
            .spawn(Transform::from_rotation(Quat::from_rotation_x(
                -std::f32::consts::FRAC_PI_2,
            )))
            .id();
        let uses = [PartUse {
            shaped: Vec::new(),
            part,
            materials: vec![],
            layers: vec![],
            meshes: vec![],
            hidden_shapes: vec![],
            hidden_indices: vec![],
            allow_partial_skin: false,
            by_ancestor: false,
            no_shadow: false,
        }];
        let actor = spawn_actor(&mut commands, root, Transform::IDENTITY, &skel, &uses);
        assert!(
            !actor.drawn.is_empty(),
            "the armor must really skin to the actor"
        );
        worn_model_extras(&mut commands, &actor, PLAYER, &uses, |_| {
            Some(FormId(0x01000800))
        });
        commands
            .entity(actor.root)
            .insert(nvf_play::RefVisual(PLAYER));
        commands.insert_resource(PlayerBody::synthetic_script_models(
            (
                actor.root,
                ActorRig {
                    reference: PLAYER,
                    base: FormId::PLAYER_BASE.0,
                    body: FormId::PLAYER_BASE.0,
                    skeleton: "authored.nif".into(),
                    skel,
                    nodes: actor.nodes,
                    base_scale: 1.0,
                },
            ),
            None,
        ));
        actor.root
    }

    fn scene(app: &mut App, read: impl FnOnce(&mut fnv_game::nif_blocks::SceneMirror)) {
        read(
            &mut app
                .world_mut()
                .resource_mut::<ScriptState>()
                .rt
                .as_mut()
                .unwrap()
                .game
                .scene,
        );
    }

    #[test]
    fn codemod_cape_runs_in_production_mirror_and_bone_override_schedule() {
        let (mut app, files) = crate::outfits::tests::asset_fixture_with(|data| {
            std::fs::write(data.join("meshes/cape.nif"), cape_nif()).unwrap();
        });
        app.add_plugins((
            MinimalPlugins,
            TransformPlugin,
            CodemodBridgePlugin,
            crate::nif_mirror::NifMirrorPlugin,
            crate::limbs::LimbsPlugin,
        ))
        .insert_resource(PlayerControl {
            pov: Pov::Third,
            ..default()
        })
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f32(
            1.0 / 60.0,
        )));
        let package = tempfile::tempdir().unwrap();
        std::fs::write(package.path().join("codemod.toml"), CAPE_MANIFEST).unwrap();
        std::fs::write(package.path().join("mod.wasm"), CAPE_COMPONENT).unwrap();
        let mut launch = Launch::discover(
            None,
            Arc::new(fnv_vfs::Vfs::open(files.path(), &[]).unwrap()),
            &[],
            Some(package.path()),
        )
        .unwrap();
        codemod_visual::install(&mut app, &mut launch);
        codemod_save_fixture::insert_codemod_save_fixture(&mut app, &launch);
        app.world_mut()
            .spawn((Transform::from_xyz(0., 105., 180.), PlayerCamera));
        let root = app.world_mut().run_system_once(spawn_rig).unwrap();
        let host = nvf_play::codemods::visual_host(app.world().resource::<ScriptState>()).unwrap();
        host.lock().unwrap().set_visual_epochs(u64::MAX / 2);
        assert!(host.lock().unwrap().visual_active("cape"));
        host.lock().unwrap().lift_visual_time_limit();
        app.world_mut().resource_mut::<VisualRuntime>().budget = Duration::MAX;
        let skel = app.world().get::<LiveSkeleton>(root).unwrap();
        let anchor = skel.bone(ANCHOR).unwrap();
        let bones: [_; 4] = std::array::from_fn(|i| {
            let index = skel.bone(&format!("Cape{}", i + 1)).unwrap();
            let bone = skel.get(index).unwrap();
            (index, bone.entity, bone.bind)
        });
        let (_, rig) = app.world().resource::<PlayerBody>().third_rig().unwrap();
        app.world_mut().entity_mut(root).insert((
            rig,
            InheritedVisibility::VISIBLE,
            crate::limbs::LimbRig {
                data: FormId(1),
                chains: vec![(
                    0,
                    fnv_combat::data::Limb::Torso,
                    vec![bones[0].1, bones[1].1],
                    None,
                )],
                radii: vec![],
                models: vec![],
            },
        ));
        app.init_resource::<HitParts>();
        scene(&mut app, |scene| scene.watch(FormId::PLAYER_REF));
        app.update();

        let mut previous: Option<[Vec3; 4]> = None;
        let mut moved = [false; 4];
        for frame in 0..12 {
            let translation = [frame as f32 * 0.25, 0.0, 90.0];
            scene(&mut app, |scene| {
                scene.push_edit(SceneEdit::ForModel {
                    view: ModelView::ThirdPerson,
                    edit: Box::new(SceneEdit::Translation {
                        r: FormId::PLAYER_REF,
                        node: ANCHOR.into(),
                        v: translation,
                    }),
                });
            });
            app.update();
            let world = app.world();
            let base = world.resource::<BoneOverrides>();
            assert_eq!(
                base.local_transform(root, anchor)
                    .unwrap()
                    .translation
                    .to_array(),
                translation
            );
            let positions = bones.map(|(index, entity, bind)| {
                assert_eq!(base.local_transform(root, index), Some(bind));
                let parent = world.get::<ChildOf>(entity).unwrap().parent();
                let local = world.get::<Transform>(entity).unwrap();
                let applied = world.get::<GlobalTransform>(entity).unwrap().translation();
                let expected = world
                    .get::<GlobalTransform>(parent)
                    .unwrap()
                    .transform_point(local.translation);
                assert!(
                    applied.abs_diff_eq(expected, 0.0001),
                    "the same frame propagated the overlay"
                );
                applied
            });
            let segment = &world.resource::<HitParts>().by_ref[&PLAYER].segments[0];
            let base_point = |index| {
                Vec3::from(space::to_game(
                    base.world_transform(root, index).unwrap().translation,
                ))
            };
            assert!(Vec3::from(segment.a).abs_diff_eq(base_point(bones[0].0), 0.0001));
            assert!(Vec3::from(segment.b).abs_diff_eq(base_point(bones[1].0), 0.0001));
            if let Some(previous) = previous {
                for (i, (&previous, &current)) in previous.iter().zip(&positions).enumerate() {
                    let step = current.distance(previous);
                    assert!(
                        step < 10.0,
                        "Cape{} jumped {step} units in one frame",
                        i + 1
                    );
                    moved[i] |= step > 0.0001;
                }
            }
            previous = Some(positions);
            scene(&mut app, |scene| {
                let published = scene
                    .node_for_model(FormId::PLAYER_REF, ModelView::ThirdPerson, ANCHOR)
                    .unwrap();
                assert_eq!(published.translation, translation);
            });
        }
        assert_eq!(moved, [true; 4]);
        assert!(bones
            .iter()
            .all(|&(_, e, bind)| *app.world().get::<Transform>(e).unwrap() != bind));
        assert!(
            host.lock().unwrap().visual_active("cape"),
            "the real Wasm tier is still active"
        );

        app.world_mut().resource_mut::<PlayerControl>().pov = Pov::First;
        app.update();
        for (_, entity, bind) in bones {
            assert_eq!(app.world().get::<Transform>(entity), Some(&bind));
        }
        app.world_mut().resource_mut::<PlayerControl>().pov = Pov::Third;
        app.update();
        assert_ne!(app.world().get::<Transform>(bones[0].1), Some(&bones[0].2));

        assert!(app.world_mut().despawn(root));
        app.update();
        assert!(app
            .world()
            .resource::<BoneOverrides>()
            .local_transform(root, anchor)
            .is_none());
        let new_root = app.world_mut().run_system_once(spawn_rig).unwrap();
        app.update();
        let skel = app.world().get::<LiveSkeleton>(new_root).unwrap();
        let bone = skel.get(skel.bone("Cape1").unwrap()).unwrap();
        let (entity, bind) = (bone.entity, bone.bind);
        assert_ne!(app.world().get::<Transform>(entity), Some(&bind));
        host.lock().unwrap().shutdown();
        app.update();
        assert_eq!(app.world().get::<Transform>(entity), Some(&bind));
        assert!(!host.lock().unwrap().visual_active("cape"));
        assert!(app.world().resource::<VisualActors>().by_ref.is_empty());
    }

    #[test]
    fn mirror_publishes_base_pose_even_across_a_visual_override() {
        use fnv_game::game::RunCtx;
        use fnv_script::vm::XVal;

        let (mut app, _files) = crate::outfits::tests::asset_fixture();
        app.add_plugins((
            TransformPlugin,
            crate::nif_mirror::NifMirrorPlugin,
            BoneOverridePlugin,
        ))
        .insert_resource(nvf_play::script::fixtures::over_plugins(&[]));
        let parent = app.world_mut().spawn(Transform::IDENTITY).id();
        let skel = Arc::new(PreparedSkeleton {
            names: vec![Some("Actor Root".into()), Some(ANCHOR.into())],
            parents: vec![None, Some(0)],
            locals: vec![Transform::IDENTITY, Transform::from_xyz(0., 0., 90.)],
            by_name: [(ANCHOR.into(), 1)].into(),
            ..default()
        });
        let actor = app
            .world_mut()
            .run_system_once(move |mut commands: Commands| {
                let actor = spawn_actor(&mut commands, parent, Transform::IDENTITY, &skel, &[]);
                commands.insert_resource(PlayerBody::synthetic_script_models(
                    (
                        actor.root,
                        ActorRig {
                            reference: PLAYER,
                            base: FormId::PLAYER_BASE.0,
                            body: FormId::PLAYER_BASE.0,
                            skeleton: "".into(),
                            skel: skel.clone(),
                            nodes: actor.nodes.clone(),
                            base_scale: 1.0,
                        },
                    ),
                    None,
                ));
                actor
            })
            .unwrap();
        let root = actor.root;
        let bone = actor.nodes[1];
        app.world_mut()
            .resource_mut::<BoneOverrides>()
            .track_actor(root);
        app.add_systems(
            PostUpdate,
            (move |mut overrides: ResMut<BoneOverrides>| {
                overrides.set_local_override(
                    "authored",
                    0,
                    root,
                    1,
                    Transform::from_xyz(42., 0., 90.),
                );
            })
            .in_set(BoneOverrideSystems::Visual),
        );
        scene(&mut app, |scene| scene.watch(FormId::PLAYER_REF));
        app.update();

        for x in [10.0, 20.0] {
            let world = app.world_mut();
            let mut script = world.resource_mut::<ScriptState>();
            let game = &mut script.rt.as_mut().unwrap().game;
            fnv_extender::nvse::call(
                game,
                &RunCtx::default(),
                "setnifblocktranslation",
                Some(FormId::PLAYER_REF),
                &[
                    XVal::Str(ANCHOR.into()),
                    XVal::Num(x),
                    XVal::Num(0.),
                    XVal::Num(90.),
                    XVal::Num(1.),
                ],
            )
            .unwrap()
            .unwrap();
            app.update();
            app.update();
            let world = app.world();
            let expected = Vec3::new(x as f32, 0., 90.);
            assert_eq!(
                world
                    .resource::<BoneOverrides>()
                    .local_transform(root, 1)
                    .unwrap()
                    .translation,
                expected
            );
            assert_eq!(
                world.get::<GlobalTransform>(bone).unwrap().translation().x,
                42.0
            );
            scene(&mut app, |scene| {
                assert_eq!(
                    scene
                        .node_for_model(FormId::PLAYER_REF, ModelView::ThirdPerson, ANCHOR)
                        .unwrap()
                        .translation,
                    expected.to_array()
                );
            });
        }
    }

    #[test]
    fn held_weapon_bones_survive_a_parent_index_past_the_node_list() {
        use nvf_assets::model::ModelNode;
        let node = |parent| ModelNode {
            name: Some("##Clip".to_owned()),
            parent,
            local: bevy::math::Affine3A::IDENTITY,
            billboard: None,
            addon: None,
            damage_stages: None,
        };
        let model = [node(None), node(Some(7))];
        let mut world = World::new();
        let weapon = world.spawn_empty().id();
        let holder = world.spawn_empty().id();
        let entities = [world.spawn_empty().id(), world.spawn_empty().id()];
        let held = crate::player_body::held_weapon_bones(
            weapon,
            holder,
            Transform::IDENTITY,
            &model,
            &entities,
        );
        assert_eq!(held.len(), 3);
        assert!(held
            .iter()
            .any(|(parent, bone)| bone.entity == entities[1] && *parent == holder));
    }

    #[test]
    fn zero_esp_sky_indoors_distinguishes_exterior_and_interior_cells() {
        use nvf_play::codemod_p3b::{EnvironmentKind, EnvironmentSpec};
        use nvf_play::codemods::host_api::modifiers::{
            InstanceGeneration, OwnerScope, SessionEpoch, TierKind,
        };
        use nvf_play::codemods::host_api::owned_handles::HandleToken;
        use nvf_play::codemods::host_api::phase2b1::Rgba;
        use nvf_play::codemods::host_api::phase3b::{
            InteriorCellSpec, Phase3bAction, Phase3bCommand, Phase3bHost, SpawnPoint,
        };
        let bridge = Phase3bBridge::new();
        let owner = OwnerScope::new(
            SessionEpoch(1),
            "mod.env",
            InstanceGeneration(1),
            TierKind::Gameplay,
        );
        let tok_int = HandleToken::new(1).unwrap();
        let tok_ext = HandleToken::new(2).unwrap();
        let make_cell = |key: &str| InteriorCellSpec {
            cell_key: key.into(),
            name: key.into(),
            bounds_min: [-512.0, -512.0, -64.0],
            bounds_max: [512.0, 512.0, 512.0],
            ambient_color: Rgba {
                r: 0.2,
                g: 0.2,
                b: 0.2,
                a: 1.0,
            },
            ambient_intensity: 0.2,
            fog_color: Rgba {
                r: 0.1,
                g: 0.1,
                b: 0.1,
                a: 1.0,
            },
            fog_near: 10.0,
            fog_far: 200.0,
            ambient_audio: None,
            default_spawn: SpawnPoint {
                pos: [0.0, 0.0, 10.0],
                yaw: 0.0,
            },
            shell_asset: None,
            allow_fast_travel: false,
        };
        bridge.apply_actions(&[
            Phase3bAction::Command {
                owner: owner.clone(),
                command: Phase3bCommand::DefineInteriorCell {
                    token: tok_int,
                    spec: make_cell("c_int"),
                },
            },
            Phase3bAction::Command {
                owner: owner.clone(),
                command: Phase3bCommand::DefineInteriorCell {
                    token: tok_ext,
                    spec: make_cell("c_ext"),
                },
            },
        ]);
        bridge
            .set_cell_environment(
                &owner,
                tok_ext,
                EnvironmentSpec {
                    kind: EnvironmentKind::Exterior,
                    climate: None,
                },
            )
            .unwrap();
        let cells = bridge.snapshot_interiors().1;
        let find = |key: &str| {
            cells
                .iter()
                .find(|c| c.spec.cell_key == key)
                .unwrap()
                .form_id
        };
        let id_int = find("c_int");
        let id_ext = find("c_ext");

        let mut s_ext = crate::world::Streamer {
            radius: 0,
            loaded: default(),
            fades: default(),
            fade_secs: 0.0,
            settled: true,
            arrival: None,
            per_frame: 1,
            spawning: default(),
            dying: default(),
            ahead: default(),
            hide: default(),
            interior: Some(id_ext),
            light_scale: 1.0,
            managed: default(),
            manage_actors: false,
            stats: default(),
            buffer: default(),
            centre: None,
            waiting: default(),
            model_overrides: default(),
            travels: 0,
            coop_areas: default(),
        };
        let sky_out = crate::sky::SkyState::default();
        assert!(!crate::sky::indoors(Some(&s_ext), Some(&sky_out)));

        let mut sky_in = crate::sky::SkyState::default();
        sky_in.interior = codemod_world_builder::zero_esp_cell_lighting(&bridge, id_int);
        assert!(crate::sky::indoors(Some(&s_ext), Some(&sky_in)));

        s_ext.interior = Some(0x0000_1234);
        assert!(crate::sky::indoors(Some(&s_ext), Some(&sky_out)));
    }
}
