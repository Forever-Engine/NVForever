//! Narrow host seams shared between `nvf-codemod-host` and `nvforever`.
//!
use bevy::camera::visibility::RenderLayers;
use bevy::light::NotShadowCaster;
use bevy::math::Affine3A;
use bevy::pbr::{DistanceFog, FogFalloff};
use bevy::prelude::*;
use fnv_collide::ragdoll::Ragdoll;
use fnv_collide::Iso;
use fnv_nav::{NavGraph, PathParams, Place, Space};
use fnv_phys::BodyState;
use fnv_sim::FormId;
use nvf_assets::actor::{LiveBone, PreparedSkeleton};
use nvf_assets::model::PreparedModel;
use nvf_assets::nif_material::NifMaterial;
use nvf_play::space;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RenderSet {
    ImageSpaceGrade,
}

/// Primary water reflection layer (matches `Slot::A.layers().1` / `reflection::WATER_LAYER`).
pub const WATER_LAYER: usize = Slot::A.layers().1;

/// World decal render layer (matches `Slot::A.layers().2` / `decals::DECAL_LAYER`).
pub const DECAL_LAYER: usize = Slot::A.layers().2;

/// Decal front-fade factor for world decals (matches `decals::WORLD_FRONT_FADE`).
pub const WORLD_FRONT_FADE: f32 = 3.0;

/// Cross-crate system ordering sets configured by `nvforever::codemod_bridge`.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HostSet {
    /// Ordered with `nvforever::nif_mirror::MirrorSystems`.
    MirrorSystems,
    /// Ordered with `nvforever::tool_panel::attach`.
    ToolPanelAttach,
    /// Ordered with `nvforever::tool_panel::draw`.
    ToolPanelDraw,
}

/// Cross-crate render-world ordering sets configured by `nvforever::codemod_bridge`.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RenderHostSet {
    /// Ordered with `fullscreen_material_system::<nvforever::imagespace::ImageSpaceGrade>`.
    ImageSpacePostProcess,
}

fn twin_layer(slot: Slot, layer: usize) -> usize {
    let (place, water, decal) = slot.layers();
    for s in Slot::ALL {
        let (p, w, d) = s.layers();
        if layer == p {
            return place;
        } else if layer == w {
            return water;
        } else if layer == d {
            return decal;
        }
    }
    layer
}

/// Translate the place, water and decal layers to the destination slot.
pub fn twin_layers(slot: Slot, layers: &RenderLayers) -> RenderLayers {
    layers.iter().map(|l| twin_layer(slot, l)).collect()
}

/// Restore saved `RenderLayers` for a slot-tagged entity (matches `place_layers::restored`).
pub fn restored_place_layers(
    placed: Option<&PlaceLayered>,
    before: Option<&RenderLayers>,
) -> Option<RenderLayers> {
    match (placed, before) {
        (Some(p), b) => Some(twin_layers(p.0, b.unwrap_or_default())),
        (None, Some(b)) => Some(twin_layers(Slot::A, b)).filter(|l| *l != RenderLayers::default()),
        (None, None) => None,
    }
}

/// Synced corpse marker component (mirrors presence of `nvforever::ragdoll::Corpse`).
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct IsCorpse;

/// Marker requesting `nvforever::player_body::PlayerThirdLayer` on an attached prop.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct PlayerThirdLayer;

/// Lens mount shared by the scope renderer and Code Mods camera queries.
#[derive(Component, Debug, Clone, Copy)]
pub struct ScopeLensMount {
    pub radius: f32,
}

/// Synced snapshot of `nvforever::player_body::PlayerBody` fields read by Code Mods.
#[derive(Resource, Default, Clone)]
pub struct PlayerBodySnapshot {
    pub third_rig: Option<(Entity, ActorRig)>,
    pub third_person_root: Option<Entity>,
    pub first_rig: Option<(Entity, ActorRig)>,
    pub first_person_drawn: bool,
    pub first_person_sighting: Option<Entity>,
    pub first_person_sighting2: Option<Entity>,
    pub third_person_layer: RenderLayers,
    pub worn: Vec<FormId>,
    pub aimed_lens_model: Option<Entity>,
    pub first_person_weapon: Option<(FormId, Entity, Option<Entity>)>,
}

const FIRST_PERSON_SIGHTING_NODES: [&str; 2] = ["##SightingNode", "SightingNode"];

impl PlayerBodySnapshot {
    pub fn third_rig(&self) -> Option<(Entity, ActorRig)> {
        self.third_rig.clone()
    }

    pub fn script_rig(&self, first_person: bool) -> Option<(Entity, ActorRig)> {
        if first_person {
            self.first_rig.clone()
        } else {
            self.third_rig.clone()
        }
    }

    pub fn first_person_drawn(&self) -> bool {
        self.first_person_drawn
    }

    pub fn first_person_mount(&self, name: &str) -> Option<Entity> {
        if FIRST_PERSON_SIGHTING_NODES
            .iter()
            .any(|n| n.eq_ignore_ascii_case(name))
        {
            self.first_person_sighting
        } else if name.eq_ignore_ascii_case("##SightingNode2") {
            self.first_person_sighting2
        } else {
            None
        }
    }

    pub fn third_person_root(&self) -> Option<Entity> {
        self.third_person_root
            .or_else(|| self.third_rig.as_ref().map(|(root, _)| *root))
    }

    pub fn third_person_layer(&self) -> RenderLayers {
        self.third_person_layer.clone()
    }

    pub fn worn(&self) -> &[FormId] {
        &self.worn
    }

    pub fn aimed_lens_model(&self) -> Option<Entity> {
        self.aimed_lens_model
    }

    pub fn held_model(&self, weapon: FormId) -> Option<Entity> {
        self.first_person_weapon
            .filter(|(id, _, _)| *id == weapon)
            .map(|(_, model, _)| model)
    }

    pub fn sighting_node(&self, weapon: FormId) -> Option<Entity> {
        self.first_person_weapon
            .filter(|(id, _, _)| *id == weapon)
            .and_then(|(_, _, sight)| sight)
    }
}

/// Clone a `NifMaterial` as a first-person arms or prop material.
pub fn arms_material(
    materials: &mut Assets<NifMaterial>,
    m: &Handle<NifMaterial>,
) -> Handle<NifMaterial> {
    let Some(mut copy) = materials.get(m).cloned() else {
        return m.clone();
    };
    copy.extension.shade_light = true;
    copy.extension.first_person = true;
    materials.add(copy)
}

/// Compass heading a root transform faces (matches `nav::tr_heading`).
pub fn tr_heading(t: &Transform) -> f32 {
    let f = t.rotation * Vec3::Y;
    f.x.atan2(f.y)
}

/// Bidirectional bridge to `nvforever::tool_panel::ToolPanel`.
#[derive(Resource, Default, Debug, Clone, Copy)]
pub struct ToolPanelState {
    pub devtools_open: bool,
    pub ready: bool,
    pub other_open: bool,
}

impl ToolPanelState {
    pub fn is_devtools_open(&self) -> bool {
        self.devtools_open
    }

    pub fn set_devtools_open(&mut self, open: bool) {
        self.devtools_open = open;
    }

    pub fn is_ready(&self) -> bool {
        self.ready
    }

    pub fn any_open(&self) -> bool {
        self.devtools_open || self.other_open
    }
}

/// Attack/reload kind mirrored from `nvforever::attack_anims::Move`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttackMove {
    Attack,
    Reload,
    ReloadRound,
    BlockHit,
    Recoil,
}

/// Attack/reload event mirrored from `nvforever::attack_anims::PlayAttack`.
#[derive(Message, Clone, Copy, Debug)]
pub struct PlayAttackEvent {
    pub actor: u32,
    pub weapon: Option<FormId>,
    pub melee: bool,
    pub kind: AttackMove,
}

/// Reload clip lengths mirrored from `nvforever::attack_anims::ReloadTiming`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReloadTiming {
    pub reload_len: Option<f32>,
    pub reload_open_len: Option<f32>,
}

/// Reload timings per actor mirrored from `nvforever::attack_anims::AttackTimes`.
#[derive(Resource, Default)]
pub struct ReloadTimings {
    pub reloads: HashMap<u32, (FormId, ReloadTiming)>,
}

/// NPC weapon, idle and furniture inputs synced only while a motion mod holds claims.
#[derive(Resource, Default)]
pub struct NpcMotionInputs {
    pub active: bool,
    pub headings: Vec<(u32, f32)>,
    pub feet: Vec<(u32, [f32; 3])>,
    pub busy: Vec<u32>,
    pub weapons: Vec<(u32, String, bool)>,
}

/// Skeleton ragdoll layout for a living powered rig (mirrors the fields of `Corpse` used by `codemod_rig`).
#[derive(Clone, Default)]
pub struct RigRagdoll {
    pub data: Arc<Ragdoll>,
    pub bones: Vec<usize>,
    pub body_of: Vec<Option<usize>>,
}

impl RigRagdoll {
    pub fn body_bones(&self) -> &[usize] {
        &self.bones
    }
}

/// Host-built ragdoll + body-part table prepared for a requested powered rig.
#[derive(Clone)]
pub struct PreparedRigRagdoll {
    pub ragdoll: RigRagdoll,
    pub parts: Vec<u8>,
}

/// Prepared ragdolls keyed by actor reference (`Some(None)` means the skeleton has no ragdoll).
#[derive(Resource, Default)]
pub struct PreparedRigRagdolls {
    pub entries: HashMap<u32, Option<PreparedRigRagdoll>>,
}

/// Bone world transform (Bevy space) as a game-space pose (matches `ragdoll::game_iso`).
pub fn game_iso(a: &Affine3A) -> Iso {
    let col = |c: bevy::math::Vec3A| Vec3::from(space::to_game(Vec3::from(c))).normalize_or_zero();
    let (x, y, z) = (
        col(a.matrix3.x_axis),
        col(a.matrix3.y_axis),
        col(a.matrix3.z_axis),
    );
    Iso {
        translation: space::to_game(Vec3::from(a.translation)),
        rotation: [x.x, y.x, z.x, x.y, y.y, z.y, x.z, y.z, z.z],
    }
}

/// Game-space pose with uniform scale as a Bevy world transform (matches `ragdoll::bevy_affine`).
pub fn bevy_affine(translation: [f32; 3], r: &[f32; 9], scale: f32) -> Affine3A {
    let col = |j: usize| space::to_bevy([r[j], r[3 + j], r[6 + j]]) * scale;
    Affine3A::from_cols(
        col(0).into(),
        col(1).into(),
        col(2).into(),
        space::to_bevy(translation).into(),
    )
}

/// Set local bone transforms from ragdoll body states (matches `ragdoll::write_bones`).
pub fn write_bones(
    rig: &ActorRig,
    body_of: &[Option<usize>],
    bodies: &[Option<BodyState>],
    globals: &Query<&GlobalTransform>,
    transforms: &mut Query<&mut Transform>,
) {
    let Ok(root) = globals.get(rig.nodes[0]).map(|g| g.affine()) else {
        return;
    };
    let scale = root.matrix3.x_axis.length();
    let n = rig.nodes.len().min(rig.skel.parents.len());
    let mut global: Vec<Affine3A> = Vec::with_capacity(n);
    global.push(root);
    for i in 1..n {
        let parent = global[rig.skel.parents[i].filter(|&p| p < i).unwrap_or(0)];
        let body = body_of
            .get(i)
            .copied()
            .flatten()
            .and_then(|b| bodies.get(b).copied().flatten());
        let g = match body {
            Some(b) => {
                let own = rig
                    .skel
                    .bind_world
                    .get(i)
                    .map_or(1.0, |w| w.matrix3.x_axis.length());
                let g = bevy_affine(b.translation, &b.rotation, scale * own);
                if let Ok(mut t) = transforms.get_mut(rig.nodes[i]) {
                    let (_, rotation, translation) =
                        (parent.inverse() * g).to_scale_rotation_translation();
                    if rotation.is_finite() && translation.is_finite() {
                        t.translation = translation;
                        t.rotation = rotation.normalize();
                    }
                }
                g
            }
            None => {
                parent
                    * transforms
                        .get(rig.nodes[i])
                        .map_or(Affine3A::IDENTITY, |t| t.compute_affine())
            }
        };
        global.push(g);
    }
}

/// Transiently borrowed `Arc<NavGraph>` for read-only path planning in `codemod_anim_ik`.
/// Dropped immediately after so `NavState::graph_mut()` retains exclusive access.
#[derive(Resource, Default)]
pub struct TransientNavGraph(pub Option<Arc<NavGraph>>);

/// Plan a deterministic navmesh path (matches `nav::NavState::find_navmesh_path`).
pub fn find_navmesh_path(
    graph: &NavGraph,
    space: Space,
    from: [f32; 3],
    to: [f32; 3],
) -> Result<Vec<[f32; 3]>, String> {
    if !from.iter().all(|v| v.is_finite()) || !to.iter().all(|v| v.is_finite()) {
        return Err("non-finite navmesh path coordinates".to_string());
    }
    let path = graph
        .find_path(
            Place { space, pos: from },
            Place { space, pos: to },
            &PathParams::default(),
        )
        .map_err(|e| e.to_string())?;
    let mut points = Vec::new();
    for leg in path.legs {
        for pt in leg.points {
            if points.last().copied() != Some(pt) {
                points.push(pt);
            }
        }
    }
    Ok(points)
}

/// Queued runtime navmesh region removals produced by `codemod_destruct`, drained into
/// `NavState::graph_mut()` by `nvforever::codemod_bridge`.
#[derive(Resource, Default)]
pub struct PendingNavRemovals(pub Vec<u32>);

/// Standalone `NavGraph` owner for headless tests without `nvforever::nav::NavState`.
#[derive(Resource)]
pub struct LocalNavGraph(pub Arc<NavGraph>);

impl LocalNavGraph {
    pub fn from_graph(graph: Arc<NavGraph>) -> Self {
        Self(graph)
    }

    pub fn graph_mut(&mut self) -> Option<&mut NavGraph> {
        Arc::get_mut(&mut self.0)
    }
}

/// Queued Phase 2C AI directive updates drained by `nvforever::codemod_bridge` into `Residents`.
#[derive(Resource, Default)]
pub struct PendingCodemodAi {
    pub sets: Vec<(
        u32,
        u64,
        nvf_play::codemod_p2a::fnv_codemod::phase2c::AiOrderSpec,
    )>,
    pub clears: Vec<u32>,
}

/// Application hooks registered once at startup by `nvforever::codemod_bridge::connect`.
pub struct Host {
    pub spawn_projectile_model: fn(&mut Commands, Entity, &PreparedModel, Transform) -> Entity,
    pub wind: fn(&World) -> Option<Vec2>,
}

static HOST: OnceLock<Host> = OnceLock::new();

pub fn connect(hooks: Host) {
    HOST.get_or_init(|| hooks);
}

pub(crate) fn host() -> Option<&'static Host> {
    HOST.get()
}

/// Fallback projectile model spawner when running headless without `nvforever` host hooks.
pub(crate) fn spawn_projectile_model(
    commands: &mut Commands,
    parent: Entity,
    pm: &PreparedModel,
    place: Transform,
) -> Entity {
    if let Some(h) = host() {
        return (h.spawn_projectile_model)(commands, parent, pm, place);
    }
    let local = |a: &Affine3A| {
        let (scale, rotation, translation) = a.to_scale_rotation_translation();
        Transform {
            translation,
            rotation,
            scale,
        }
    };
    let holder = commands
        .spawn((place, Visibility::Inherited, ChildOf(parent)))
        .id();
    let nodes: Vec<Entity> = pm
        .nodes
        .iter()
        .map(|n| {
            commands
                .spawn((local(&n.local), Visibility::Inherited))
                .id()
        })
        .collect();
    for (n, e) in pm.nodes.iter().zip(&nodes) {
        commands
            .entity(n.parent.map_or(holder, |p| nodes[p]))
            .add_child(*e);
    }
    for s in &pm.shapes {
        let e = commands
            .spawn((
                Mesh3d(s.mesh.clone()),
                MeshMaterial3d(s.material.clone()),
                local(&s.own),
                Visibility::Inherited,
                NotShadowCaster,
            ))
            .id();
        commands
            .entity(s.node.map_or(holder, |n| nodes[n]))
            .add_child(e);
    }
    holder
}

/// The main world camera, the player's view (docs/design/layer4-play.md §2, "The main
/// view"): put once on the camera `setup` spawns (main.rs) and never moved, with or without
/// `--play` (`nvf_play::PlayerCamera` joins it on the same entity with `--play`). Systems
/// that mean "where the player looks from" (streaming, level of detail, grass, water,
/// particles, actors' heads and feet) find the camera by [`WorldCamera`], not as the only
/// `Camera3d`: menus and scopes spawn 3D cameras of their own [design: issue #1753].
#[derive(Component)]
pub struct FlyCam {
    pub yaw: f32,
    pub pitch: f32,
    /// World units per second.
    pub speed: f32,
}

/// Query filter for the main world camera (the player's view): the [`FlyCam`] camera, never
/// the water reflection's, a scope lens's or a menu view's `Camera3d` beside it. The
/// `Without<ReflectionCamera>` keeps queries that also write the reflection camera
/// disjoint from it (`reflection::update_reflection`) [design: issue #1753].
pub type WorldCamera = (With<Camera3d>, With<FlyCam>, Without<ReflectionCamera>);

/// A place's layer slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Slot {
    #[default]
    A,
    B,
    C,
}

impl Slot {
    pub const ALL: [Slot; 3] = [Slot::A, Slot::B, Slot::C];

    /// (place, water, decal) layers.
    pub const fn layers(self) -> (usize, usize, usize) {
        match self {
            Slot::A => (0, 1, 12),
            Slot::B => (5, 6, 24),
            Slot::C => (27, 32, 33),
        }
    }

    pub const fn place(self) -> usize {
        self.layers().0
    }
}

/// On an entity under a slot-B or slot-C root whose layers `tag` made its place's twins.
/// Slot-A entities get none, so with the row off nothing does [design, #5771].
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaceLayered(pub Slot);

/// On the cameras and lights that go with the player, and so see or light the current
/// place whichever slot it holds: the main camera, the water's mirror, the scope's lens,
/// JIP's extra cameras, the minimap's camera, the sun, the arms' shade light, the flashlight
/// (the Pip-Boy light) and photo mode's lights. `follow` re-slots their own layers; no copy
/// of them is kept, so what other systems set on them stays (the mirror's flat clouds,
/// reflection/clouds.rs; the creator's studio, creator_view.rs) [design, #5771].
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct SlotAware;

/// On the top of a tree of shapes and lights that hangs under no place's root and is shown in
/// the world wherever the player is: what Code Mods put there (objects, projectiles,
/// particles, lights). `tag` draws it in the current place and `carry` takes it along at a
/// crossing, so it is seen as it is with the row off. It counts only on an entity without a
/// parent: a tree later hung under a place (on an actor's bone) is that place's, one under a
/// menu's node is left alone [design, #9819].
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct InCurrentPlace;

/// On the top of such a tree when it stands in for something already placed (a Code Mod's
/// model in a reference's stead, which hides the reference): it is drawn in that entity's
/// place, not in the current one, so what was swapped outdoors stays outdoors. `slot` is that
/// place's, kept by `carry`. It goes before [`InCurrentPlace`], and is taken off again when
/// the entity turns out to hang under no place itself (a mod's own object) [design, #9819].
#[derive(Component, Debug, Clone, Copy)]
pub struct InPlaceOf {
    pub of: Entity,
    pub slot: Option<Slot>,
}

impl InPlaceOf {
    pub fn new(of: Entity) -> InPlaceOf {
        InPlaceOf { of, slot: None }
    }
}

/// An actor's skeleton as spawned, until its parts are matched (`LimbRig`).
#[derive(Component, Clone)]
pub struct ActorRig {
    pub reference: u32,
    pub base: u32,
    /// The base its body comes from: a creature's Model/Animation source (a template's
    /// pick), else `base`. Its body part data goes with the skeleton
    /// (`CombatForms::body_parts_for`).
    pub body: u32,
    pub skeleton: String,
    pub skel: Arc<PreparedSkeleton>,
    /// The skeleton's node entities, in `skel` order.
    pub nodes: Vec<Entity>,
    /// A creature's base scale (CREA BNAM) drawn on top of the reference's scale
    /// (`actors.rs`); 1 for NPCs and the player. Its gore is thrown at this size too
    /// (`dismember.rs`, #1587).
    pub base_scale: f32,
}

#[derive(Component)]
pub struct ReflectionCamera;

#[derive(Component)]
pub struct WorldRoot;

#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CameraSubmerged(pub bool);

pub const ARMS_LAYER: usize = 3;

pub const OUTDOOR_FAR: f32 = 400_000.0;

pub const FLAT_CLOUD_LAYER: usize = 20;

pub fn game_to_bevy() -> Transform {
    Transform::from_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2))
}

pub fn bevy_to_game(p: Vec3) -> Vec3 {
    Vec3::new(p.x, -p.z, p.y)
}

pub fn initial_fog() -> DistanceFog {
    DistanceFog {
        color: Color::WHITE,
        falloff: FogFalloff::Linear {
            start: 8_000.0,
            end: 20_000.0,
        },
        ..default()
    }
}

/// The held weapon's nodes as bones of the rig's skeleton (#8910): the holder, unnamed,
/// under the `Weapon` bone (it stands for the model's root, whose own transform is left
/// out, #9461), then the model's nodes, parents first, named or not (an unnamed
/// node keeps the chain whole but is not listed by name). Their entities and places are
/// [`spawn_weapon_nodes`]'s; the named shapes the clips may move follow later.
pub fn held_weapon_bones(
    weapon: Entity,
    holder: Entity,
    holder_place: Transform,
    nodes: &[nvf_assets::model::ModelNode],
    entities: &[Entity],
) -> Vec<(Entity, LiveBone)> {
    let depth = |mut i: usize| {
        let mut d = 0;
        // A parent index past the node list ends the walk (malformed model).
        while let Some(p) = nodes
            .get(i)
            .and_then(|n| n.parent)
            .filter(|_| d <= nodes.len())
        {
            i = p;
            d += 1;
        }
        d
    };
    let mut order: Vec<usize> = (0..nodes.len().min(entities.len())).collect();
    order.sort_by_key(|&i| depth(i));
    std::iter::once((
        weapon,
        LiveBone {
            name: None,
            entity: holder,
            parent: None,
            bind: holder_place,
        },
    ))
    .chain(order.into_iter().map(|i| {
        let n = &nodes[i];
        let parent = n
            .parent
            .and_then(|p| entities.get(p).copied())
            .unwrap_or(holder);
        (
            parent,
            LiveBone {
                name: n.name.clone(),
                entity: entities[i],
                parent: None,
                bind: Transform::from_matrix(Mat4::from(n.local)),
            },
        )
    }))
    .collect()
}

/// Keep the authored transform tree under its weapon holder. The animator and
/// the scene mirror use the same entities [design, #5524].
pub fn spawn_weapon_nodes(
    commands: &mut Commands,
    holder: Entity,
    nodes: &[nvf_assets::model::ModelNode],
) -> Vec<Entity> {
    let entities: Vec<_> = nodes
        .iter()
        .map(|node| {
            let transform = Transform::from_matrix(Mat4::from(node.local));
            let mut entity = commands.spawn((transform, Visibility::Inherited));
            if let Some(name) = &node.name {
                entity.insert(Name::new(name.clone()));
            }
            entity.id()
        })
        .collect();
    for (node, &entity) in nodes.iter().zip(&entities) {
        commands
            .entity(node.parent.map_or(holder, |parent| entities[parent]))
            .add_child(entity);
    }
    entities
}
