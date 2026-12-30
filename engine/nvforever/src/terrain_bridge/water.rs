//! Host systems and integration tests for nvf_terrain::water.

pub(crate) use nvf_terrain::water::*;
use crate::lod::LodState;
use crate::reflection::{Reflection, WATER_LAYER};
use crate::river_flow::{surface_flow, FlowDirection};
use crate::ripples::Ripples;
use crate::sky::SkyState;
use crate::world::{Streamer, WorldData, WorldRoot};
use bevy::asset::uuid_handle;
use bevy::camera::visibility::RenderLayers;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::render::render_resource::BufferUsages;
use bevy::render::storage::ShaderBuffer;
use bevy::shader::Shader;
use bevy::tasks::futures::check_ready;
use bevy::tasks::AsyncComputeTaskPool;
#[cfg(test)]
use fnv_world::land::SIDE;
use fnv_world::sky::ColorType;
use fnv_world::CELL_SIZE;
use nvf_assets::model::ModelCtx;
#[cfg(test)]
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::HashSet;
use nvf_shader_types::ShotRingUniform;
// Keep the newest crossings under automatic fire. The shader stops at the first empty slot.
use nvf_shader_types::MAX_SHOT_RINGS;

pub struct WaterPlugin;

impl Plugin for WaterPlugin {
    fn build(&self, app: &mut App) {
        const CAUSTICS: Handle<Shader> = uuid_handle!("dcc81bbe-64d4-40df-a75d-ce8d410c5e16");
        nvf_terrain::shaders::caustics(app, CAUSTICS);
        nvf_terrain::shaders::water(app);
        app.add_plugins(MaterialPlugin::<WaterMaterial>::default())
            .init_resource::<WaterCache>()
            .init_resource::<DistantWater>()
            .init_resource::<WaterRemaps>()
            .add_plugins(crate::underwater::UnderwaterFogPlugin)
            .add_systems(PostUpdate, update_shot_rings.run_if(resource_exists::<nvf_play::combat::ShotVisuals>))
            .add_systems(PostUpdate, script_drawn_water.before(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate).before(bevy::asset::AssetEventSystems));
        add_update_systems(app);
    }
}

pub(crate) fn add_update_systems(app: &mut App) {
    app.add_systems(
        Update,
        (
            sync_remaps.before(crate::world::stream),
            // After streaming and distant water so newly created materials get the
            // current sky, sun, and water-effects params on their first frame.
            update_water_sky.after(crate::sky::update_sky).after(crate::world::stream).after(distant_water),
            // After the LOD chose its chunks this frame (the water covers them).
            distant_water.after(crate::world::stream).after(crate::lod::update_lod),
        ),
    );
}

/// One material per water type FormID, whether it reflects (placed water whose PWAT
/// does not: [`water_material`]) and whether it is placed water (its opacity capped at
/// the above fog's amount), and the shared cell-sized plane.
#[derive(Resource, Default)]
pub struct WaterCache {
    materials: HashMap<(u32, bool, bool, FlowDirection), Handle<WaterMaterial>>,
    plane: Option<Handle<Mesh>>,
    /// The water-pixel counter ([`WaterMaterial::seen`]), made with the first material.
    seen: Option<Handle<ShaderBuffer>>,
}

/// Combat places each crossing at the waterline when the shot reaches it. The material
/// only needs its start time: expanding the ring costs no per-frame asset changes.
#[allow(clippy::too_many_arguments)]
fn update_shot_rings(
    time: Res<Time>,
    graphics: Res<crate::graphics::Graphics>,
    world: Res<WorldData>,
    streamer: Res<Streamer>,
    mut shots: ResMut<nvf_play::combat::ShotVisuals>,
    mut rings: Local<ShotRings>,
    cache: Res<WaterCache>,
    mut materials: ResMut<Assets<WaterMaterial>>,
) {
    if rings.live.is_empty() && shots.water_entries.is_empty() {
        return;
    }
    let space = (world.world, streamer.interior);
    if !graphics.water_effects || rings.space != Some(space) {
        rings.live.clear();
        rings.space = Some(space);
    }
    let now = time.elapsed_secs_f64();
    rings.expire(now);
    if !shots.water_entries.is_empty() {
        for entry in shots.water_entries.drain(..) {
            if graphics.water_effects {
                rings.push(entry, now, time.elapsed_secs_wrapped());
                let point = entry.point;
                let name = match entry.kind {
                    nvf_play::combat::WaterImpact::Bullet => "shot ring",
                    nvf_play::combat::WaterImpact::HeavyEntry => "heavy entry ring",
                    nvf_play::combat::WaterImpact::Blast(_) => "blast wave",
                };
                debug!("water: {name} at ({:.0}, {:.0}, {:.0})", point[0], point[1], point[2]);
            }
        }
    }
    let mut packed = [ShotRingUniform::default(); MAX_SHOT_RINGS];
    for (slot, (_, entry)) in packed.iter_mut().zip(&rings.live) {
        *slot = *entry;
    }
    // This also seeds materials streamed in while a ring is still travelling.
    for h in cache.materials.values() {
        if materials.get(h).is_some_and(|m| m.params.shot_rings != packed) {
            if let Some(mut m) = materials.get_mut(h) {
                m.params.shot_rings = packed;
            }
        }
    }
}

impl WaterCache {
    /// Water materials made (the stress census).
    pub fn len(&self) -> usize {
        self.materials.len()
    }

    /// Tell every water material which plane the reflection texture shows, and the
    /// matrix its lookup takes ([`WaterParams::reflection_clip_from_world`]).
    pub fn set_reflection_plane(&self, materials: &mut Assets<WaterMaterial>, plane: Vec4, clip_from_world: Mat4) {
        for h in self.materials.values() {
            if materials.get(h).is_some_and(|m| m.params.reflection_plane != plane || m.params.reflection_clip_from_world != clip_from_world) {
                if let Some(mut m) = materials.get_mut(h) {
                    m.params.reflection_plane = plane;
                    m.params.reflection_clip_from_world = clip_from_world;
                }
            }
        }
    }

    /// Tell every water material which water's drawn pixels to count ([`WaterParams::seen_plane`]).
    pub fn set_seen_plane(&self, materials: &mut Assets<WaterMaterial>, plane: Vec4) {
        for h in self.materials.values() {
            if materials.get(h).is_some_and(|m| m.params.seen_plane != plane) {
                if let Some(mut m) = materials.get_mut(h) {
                    m.params.seen_plane = plane;
                }
            }
        }
    }

    /// The water-pixel counter, once a water material exists.
    pub fn seen_counter(&self) -> Option<&Handle<ShaderBuffer>> {
        self.seen.as_ref()
    }

    /// Mark every water material changed, so that the renderer prepares its bind group
    /// again. Needed after an image a material samples was made anew (the reflection
    /// image at a new window size): the bind groups are not bindless and keep the old
    /// texture until the material itself changes (the ripples.rs module notes saw the
    /// same with the ripple image).
    pub fn rebind(&self, materials: &mut Assets<WaterMaterial>) {
        for h in self.materials.values() {
            if let Some(m) = materials.get_mut(h) {
                // `get_mut` alone queues no change; taking the asset does.
                m.into_inner();
            }
        }
    }

    /// A cache holding `material` alone, for tests outside this module.
    #[cfg(test)]
    pub(crate) fn holding(material: Handle<WaterMaterial>) -> Self {
        let key = (0, true, false, FlowDirection::STILL);
        Self { materials: HashMap::from([(key, material)]), ..Default::default() }
    }

    /// Tell every water material where the ripple grid lies.
    pub fn set_ripples(&self, materials: &mut Assets<WaterMaterial>, ripple: Vec4) {
        for h in self.materials.values() {
            if materials.get(h).is_some_and(|m| m.params.ripple != ripple) {
                if let Some(mut m) = materials.get_mut(h) {
                    m.params.ripple = ripple;
                }
            }
        }
    }
}

/// Water materials and the plane mesh, for spawning water.
#[derive(SystemParam)]
pub struct WaterCtx<'w> {
    remaps: Option<Res<'w, WaterRemaps>>,
    materials: ResMut<'w, Assets<WaterMaterial>>,
    cache: ResMut<'w, WaterCache>,
    reflection: Option<Res<'w, Reflection>>,
    ripples: Option<Res<'w, Ripples>>,
    buffers: ResMut<'w, Assets<ShaderBuffer>>,
}

impl WaterCtx<'_> {
    /// A cell-sized plane (game space, normal +z) centred on the origin.
    pub fn plane(&mut self, meshes: &mut Assets<Mesh>) -> Handle<Mesh> {
        self.cache
            .plane
            .get_or_insert_with(|| meshes.add(Mesh::from(Plane3d::new(Vec3::Z, Vec2::splat(CELL_SIZE / 2.0)))))
            .clone()
    }
}

/// The material for water type `wid` (built on first use). `reflects` false (a placed
/// water whose PWAT does not set "Reflects", `fnv_world::sky::placeable_water_reflects`)
/// draws the type without any reflection: no world, sky or reflection colour and no sun
/// highlight, only the water body [hypothesis, world.md §6 "Placed water"]. `placed`
/// (placed water, PWAT) caps the body's opacity seen from above at the above fog's
/// amount (`above_fog.w` = 1); cell and distant water stay opaque beyond the far plane,
/// as the cap left the lake bed showing far out in Lake Mead [design, until a far-out
/// Lake Mead comparison is made, world.md §6].
pub fn water_material(world: &WorldData, wid: u32, reflects: bool, placed: bool, exterior_position: Option<Vec3>, models: &mut ModelCtx, water: &mut WaterCtx) -> Option<Handle<WaterMaterial>> {
    let wid = water.remaps.as_ref().map_or(wid, |r| r.resolve(wid));
    // A worldspace missing from the index (not expected) flows as one without a name.
    let direction = exterior_position.map_or(FlowDirection::STILL, |pos| {
        surface_flow(world.index.worldspaces.get(&world.world).and_then(|ws| ws.edid.as_deref()), pos.truncate(), pos.z)
    });
    let key = (wid, reflects, placed, direction);
    if let Some(m) = water.cache.materials.get(&key) {
        return Some(m.clone());
    }
    let w = fnv_world::sky::water(world.lo, world.schema, wid)?;
    // Linear: the channels are heights, not colours.
    let noise = w.noise_texture.as_deref().and_then(|t| {
        let a = &mut *models;
        a.textures.get(t, false, &a.data, &mut a.images, a.formats.as_deref())
    });
    let reflection = water.reflection.as_ref().map(|r| r.image.clone());
    let ripples = water.ripples.as_ref().map(|r| r.image.clone());
    let buffers = &mut water.buffers;
    let seen = water
        .cache
        .seen
        .get_or_insert_with(|| {
            let mut b = ShaderBuffer::from(vec![0u32; 4]);
            b.buffer_usage |= BufferUsages::COPY_SRC | BufferUsages::COPY_DST;
            buffers.add(b)
        })
        .clone();
    let mut params = water_params(&w);
    if !reflects {
        params.surface.x = 0.0;
    }
    if placed {
        params.above_fog.w = 1.0;
    }
    let wind_layers = params.layers;
    let current_layers = current_layers(wind_layers, direction.velocity());
    let m = water.materials.add(WaterMaterial { params, wind_layers, current_layers, noise, reflection, ripples, seen });
    water.cache.materials.insert(key, m.clone());
    Some(m)
}

/// The material of placed water `r`: the water type of its base `pwat` (PWAT), with or without
/// its reflections; `None` when it names no water type that can be read.
pub(crate) fn placed_water_material(world: &WorldData, r: u32, pwat: u32, exterior_position: Option<Vec3>, models: &mut ModelCtx, water: &mut WaterCtx) -> Option<Handle<WaterMaterial>> {
    let wid = fnv_world::sky::placeable_water_type(world.lo, world.schema, pwat)?;
    let reflects = fnv_world::sky::placeable_water_reflects(world.lo, world.schema, pwat);
    let mat = water_material(world, wid, reflects, true, exterior_position, models, water)?;
    if !reflects {
        info!("placed water {r:08X}: its PWAT {pwat:08X} does not set Reflects, drawn without reflection");
    }
    Some(mat)
}

/// A placeable water a script enabled, drawn by nvf-play (`script_draw`): its shapes take
/// the water material, layer and tag `world::spawn_placed_water` gives one enabled from the
/// start (#9483). In `PostUpdate`, before the frame is extracted, so its model's own
/// untextured material is never drawn. Without a water type it stays its model.
fn script_drawn_water(mut commands: Commands, world: Option<Res<WorldData>>, mut models: ModelCtx, mut water: WaterCtx, shapes: Query<(Entity, &nvf_play::script_draw::WantsWater)>) {
    let Some(world) = world else { return };
    for (e, w) in &shapes {
        let mut shape = commands.entity(e);
        shape.remove::<nvf_play::script_draw::WantsWater>();
        let Some(mat) = placed_water_material(&world, w.reference, w.base, w.exterior, &mut models, &mut water) else { continue };
        shape.remove::<MeshMaterial3d<nvf_assets::NifMaterial>>().insert((
            MeshMaterial3d(mat),
            bevy::mesh::MeshTag::new(w.reference),
            RenderLayers::layer(WATER_LAYER),
        ));
        info!("placed water {:08X}: enabled by a script, drawn as water", w.reference);
    }
}

/// What [`walk_with_reads`]' visit did with a cell.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Walked {
    /// Handled without a surface read.
    Done,
    /// Handled with one read of the budget.
    Read,
    /// It needs a read and none was left: kept for a later frame.
    Later,
}

/// Visits `cells` in order, `visit(cell, may_read)` told whether a surface read is still
/// within the frame's `reads`; returns the cells it put off ([`Walked::Later`]), in order,
/// for the frames after to visit instead of the whole list (#3879).
#[cfg(test)]
pub fn walk_with_reads(cells: &[(i32, i32)], reads: usize, mut visit: impl FnMut((i32, i32), bool) -> Walked) -> Vec<(i32, i32)> {
    let mut used = 0;
    let mut later = Vec::new();
    for &c in cells {
        match visit(c, used < reads) {
            Walked::Done => {}
            Walked::Read => used += 1,
            Walked::Later => later.push(c),
        }
    }
    later
}

#[allow(clippy::too_many_arguments)]
fn spawn_distant_plane(
    commands: &mut Commands,
    root: Entity,
    world: &WorldData,
    dw: &mut DistantWater,
    models: &mut ModelCtx,
    water: &mut WaterCtx,
    c: (i32, i32),
) {
    let Some((height, wid)) = dw.surface(world, c) else { return };
    let Some(mat) = water_material(world, wid, true, false, Some(cell_water_center(c, height)), models, water) else { return };
    let mesh = water.plane(&mut models.meshes);
    let s = CELL_SIZE;
    let e = commands
        .spawn((
            Name::new(format!("Distant water {},{}", c.0, c.1)),
            Mesh3d(mesh),
            MeshMaterial3d(mat),
            Transform::from_xyz(c.0 as f32 * s + s / 2.0, c.1 as f32 * s + s / 2.0, height),
            RenderLayers::layer(WATER_LAYER),
        ))
        .id();
    commands.entity(root).add_child(e);
    dw.planes.insert(c, e);
    dw.planes_rev = dw.planes_rev.wrapping_add(1);
}

#[allow(clippy::too_many_arguments)]
pub fn distant_water(
    mut commands: Commands,
    world: Res<WorldData>,
    streamer: Res<Streamer>,
    lod: Res<LodState>,
    root: Query<Entity, With<WorldRoot>>,
    mut dw: ResMut<DistantWater>,
    mut models: ModelCtx,
    mut water: WaterCtx,
    pace: Res<crate::stream_pace::StreamPace>,
) {
    let Ok(root) = root.single() else { return };
    let on = lod.enabled && streamer.interior.is_none();
    let want_key = (world.world, lod.choice(), on);
    let dwm = &mut *dw;
    let loaded = loaded_changed(&mut dwm.loaded_seen, &mut dwm.loaded_now, streamer.loaded.keys().copied());
    // Update the wanted cells before harvesting background reads so `want_set` reflects
    // the current LOD choice.
    let choice_changed = dw.want_for != Some(want_key);
    if choice_changed {
        if dw.want_for.is_some_and(|(w, _, _)| w != world.world) {
            dw.pending_reads.clear();
            dw.in_flight.clear();
        }
        dw.want_for = Some(want_key);
        // No chosen chunk (both reaches 0): no water index is built either.
        dw.want = if on && !lod.chosen_chunks().is_empty() { cells_under(lod.chosen_chunks(), dw.candidates(&world)) } else { Vec::new() };
        let want: HashSet<(i32, i32)> = dw.want.iter().copied().collect();
        let gone: Vec<(i32, i32)> = dw.planes.keys().filter(|c| !want.contains(c)).copied().collect();
        for c in gone {
            if let Some(e) = dw.planes.remove(&c) {
                dw.planes_rev = dw.planes_rev.wrapping_add(1);
                commands.entity(e).try_despawn();
            }
        }
        dw.want_set = want;
        dw.ready.clear();
    }
    // Harvest any finished background `load_land` batches (#5248).
    let mut i = 0;
    while i < dw.pending_reads.len() {
        if let Some((task_world, results)) = check_ready(&mut dw.pending_reads[i]) {
            drop(dw.pending_reads.swap_remove(i));
            if task_world == world.world {
                for (c, v) in results {
                    dw.in_flight.remove(&c);
                    dw.record_surface(c, v);
                    if dw.want_set.contains(&c) {
                        dw.ready.push(c);
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    // A full pass when the choice or the loaded cells changed; otherwise only the cells
    // whose background reads just finished or the next read-budget slice of `unread` (#3879, #5248).
    let full = dw.built_for != Some(want_key) || loaded;
    let async_pool = (!dw.sync_reads_only).then(AsyncComputeTaskPool::try_get).flatten();
    let can_spawn_batch = dw.pending_reads.len() < MAX_PENDING_READ_BATCHES;
    if !full && dw.ready.is_empty() && (dw.unread.is_empty() || (async_pool.is_some() && !can_spawn_batch)) {
        return;
    }
    dw.built_for = Some(want_key);
    let _spending = pace.spending();
    // Above 60 fps a frame gets the same share of itself (stream_pace.rs).
    let reads_a_frame = pace.count(SURFACE_READS_PER_FRAME);
    let ws = world.index.worldspaces.get(&world.world);
    let mut batch: Vec<((i32, i32), u32, f32, u32)> = Vec::new();
    let mut sync_reads: usize = 0;

    if full {
        dw.ready.clear();
        dw.unread.clear();
        let want = std::mem::take(&mut dw.want);
        for &c in &want {
            if streamer.loaded.contains_key(&c) {
                if let Some(e) = dw.planes.remove(&c) {
                    dw.planes_rev = dw.planes_rev.wrapping_add(1);
                    commands.entity(e).try_despawn();
                }
                continue;
            }
            if dw.planes.contains_key(&c) {
                continue;
            }
            if dw.surface_known(c) {
                spawn_distant_plane(&mut commands, root, &world, &mut dw, &mut models, &mut water, c);
                continue;
            }
            if async_pool.is_some() {
                if dw.in_flight.contains(&c) {
                    continue;
                }
                if !can_spawn_batch || batch.len() >= reads_a_frame {
                    dw.unread.push_back(c);
                    continue;
                }
                if let Some((land, height, wid)) = ws
                    .and_then(|ws| world.grid_cell(c).and_then(|cell| cell.land.zip(lod_water(cell, ws)).map(|(l, (h, w))| (l, h, w))))
                {
                    dw.in_flight.insert(c);
                    batch.push((c, land, height, wid));
                    continue;
                }
            } else {
                if sync_reads >= reads_a_frame {
                    dw.unread.push_back(c);
                    continue;
                }
                sync_reads += 1;
            }
            spawn_distant_plane(&mut commands, root, &world, &mut dw, &mut models, &mut water, c);
        }
        dw.want = want;
    } else {
        // Spawn planes for any cells whose background `load_land` just completed.
        let ready = std::mem::take(&mut dw.ready);
        for c in ready {
            if streamer.loaded.contains_key(&c) || dw.planes.contains_key(&c) {
                continue;
            }
            spawn_distant_plane(&mut commands, root, &world, &mut dw, &mut models, &mut water, c);
        }
        // Pop only enough unread cells to fill this frame's read budget — O(reads_a_frame)
        // instead of rescanning the entire unread queue every frame.
        while if async_pool.is_some() { can_spawn_batch && batch.len() < reads_a_frame } else { sync_reads < reads_a_frame } {
            let Some(c) = dw.unread.pop_front() else { break };
            if streamer.loaded.contains_key(&c) || dw.planes.contains_key(&c) {
                continue;
            }
            if dw.surface_known(c) {
                spawn_distant_plane(&mut commands, root, &world, &mut dw, &mut models, &mut water, c);
                continue;
            }
            if async_pool.is_some() {
                if dw.in_flight.contains(&c) {
                    continue;
                }
                if let Some((land, height, wid)) = ws
                    .and_then(|ws| world.grid_cell(c).and_then(|cell| cell.land.zip(lod_water(cell, ws)).map(|(l, (h, w))| (l, h, w))))
                {
                    dw.in_flight.insert(c);
                    batch.push((c, land, height, wid));
                    continue;
                }
            } else {
                sync_reads += 1;
            }
            spawn_distant_plane(&mut commands, root, &world, &mut dw, &mut models, &mut water, c);
        }
    }

    if let (Some(pool), false) = (async_pool, batch.is_empty()) {
        let (lo, schema, task_world) = (world.lo, world.schema, world.world);
        dw.pending_reads.push(pool.spawn(async move {
            let results = batch
                .into_iter()
                .map(|(c, land, height, wid)| (c, visible_surface_for(lo, schema, c, height, wid, Some(land))))
                .collect();
            (task_world, results)
        }));
    }
}

/// The sky uses a directional light for the moon too. Only the sun can concentrate
/// daylight on a submerged receiver, and dark weather supplies less direct light.
#[cfg(test)]
pub fn caustic_sun(sky: &SkyState) -> Vec4 {
    caustic_sun_scaled(sky, 1.0)
}

/// [`caustic_sun`] scaled by a visual preset's resolved `[lighting] sun` multiplier
/// (bit-identical at `1.0`) [design, #7524].
pub fn caustic_sun_scaled(sky: &SkyState, sun_scale: f32) -> Vec4 {
    if sky.interior.is_some() {
        return Vec4::ZERO;
    }
    let sun = sky.sun_dir();
    if sun.y <= 0.0 {
        return Vec4::ZERO;
    }
    let base = Vec3::from_array(sky.color(ColorType::Sunlight)).max_element().clamp(0.0, 1.0);
    let light = if sun_scale == 1.0 || !sun_scale.is_finite() {
        base
    } else {
        let (lo, hi) = crate::tone_presets::LIGHTING_SCALE_RANGE;
        base * sun_scale.clamp(lo, hi)
    };
    sun.extend(light)
}

/// Keep the reflected sky in step with the sky dome (weather colours at the current hour,
/// graded by the active visual preset's `sky` and `sky_saturation` outdoors; the fog colour
/// indoors) [design, #7524].
pub fn update_water_sky(
    sky: Res<SkyState>,
    graphics: Option<Res<crate::graphics::Graphics>>,
    presets: Option<Res<crate::tone_presets::TonePresets>>,
    creator: Option<Res<nvf_play::creator::CreatorMenu>>,
    cache: Res<WaterCache>,
    mut materials: ResMut<Assets<WaterMaterial>>,
    mut last_preset_sun: Local<Option<f32>>,
) {
    let in_studio = creator.as_deref().is_some_and(nvf_play::creator::CreatorMenu::in_studio);
    let (preset_sun, preset_sky, preset_sat) = match presets.as_deref() {
        Some(t) if sky.interior.is_none() => {
            let v = t.effective_values(in_studio);
            let sun_elev = sky.sun_elevation();
            let l = v.lighting.resolve(false, sun_elev);
            (l.sun, l.sky, v.atmosphere.resolve(false, sun_elev).sky_saturation)
        }
        _ => (1.0, 1.0, 1.0),
    };
    let preset_sun_changed = *last_preset_sun != Some(preset_sun);
    if preset_sun_changed {
        *last_preset_sun = Some(preset_sun);
    }
    let (upper, horizon) = match sky.interior {
        Some(l) => {
            let f = linear(l.fog_color);
            (f, f)
        }
        // Blended across a weather fade and graded by the active visual preset, like the dome.
        None => (
            Vec3::from_array(crate::sky::apply_sky_color_preset(sky.color(ColorType::SkyUpper), preset_sky, preset_sat)),
            Vec3::from_array(crate::sky::apply_sky_color_preset(sky.color(ColorType::Horizon), preset_sky, preset_sat)),
        ),
    };
    let (upper, horizon) = (upper.extend(1.0), horizon.extend(1.0));
    let effects = graphics.is_some_and(|g| g.water_effects);
    let sun = if effects { caustic_sun_scaled(&sky, preset_sun) } else { Vec4::ZERO };
    for h in cache.materials.values() {
        let stale = materials.get(h).is_some_and(|m| {
            let layers = if effects { m.current_layers } else { m.wind_layers };
            let sun_stale = if preset_sun_changed {
                m.params.water_sun != sun
            } else {
                !m.params.water_sun.abs_diff_eq(sun, SUN_STEP) || (m.params.water_sun.w == 0.0) != (sun.w == 0.0)
            };
            m.params.sky_upper != upper || m.params.sky_horizon != horizon || sun_stale
                || m.params.layers != layers || m.params.under_fog.w != f32::from(effects)
        });
        if stale {
            if let Some(mut m) = materials.get_mut(h) {
                m.params.sky_upper = upper;
                m.params.sky_horizon = horizon;
                m.params.water_sun = sun;
                m.params.under_fog.w = f32::from(effects);
                m.params.layers = if effects { m.current_layers } else { m.wind_layers };
            }
        }
    }
}

#[cfg(test)]
mod lamp_tests {
    use super::*;
    use crate::mesh_blend_shader_tests::{compose, sources, vendored_modules};
    use bevy::shader::ShaderDefVal;

    fn cell_water() -> LampWater {
        LampWater { near: 0.0, far: 200.0, amount: 1.0, cell: true, placed: false, hue: Vec3::new(0.4, 0.8, 1.0) }
    }

    #[test]
    fn a_lamp_path_counts_only_the_water_under_the_surface() {
        // A lamp straight above a receiver 20 under the surface: 20 of water.
        assert!((lamp_path_in_water(Vec3::new(0.0, -20.0, 0.0), 0.0, Vec3::new(0.0, 60.0, 0.0)) - 20.0).abs() < 1e-4);
        // At 30 degrees above the horizon: twice the depth.
        let lamp = Vec3::new(80.0 * 3f32.sqrt(), 60.0, 0.0);
        assert!((lamp_path_in_water(Vec3::new(0.0, -20.0, 0.0), 0.0, lamp) - 40.0).abs() < 1e-3);
        // A dry receiver, and a lamp under the surface, lose nothing to the water.
        assert_eq!(lamp_path_in_water(Vec3::new(0.0, 5.0, 0.0), 0.0, Vec3::new(0.0, 60.0, 0.0)), 0.0);
        assert_eq!(lamp_path_in_water(Vec3::new(0.0, -20.0, 0.0), 0.0, Vec3::new(0.0, -5.0, 0.0)), 0.0);
    }

    #[test]
    fn the_water_lets_less_through_over_a_longer_path() {
        let w = cell_water();
        let at = |l: f32| lamp_transmission(&w, l, 20.0);
        assert!((at(0.0) - Vec3::ONE).abs().max_element() < 1e-6, "nothing lost at the surface");
        let mut last = at(0.0);
        for l in [10.0, 40.0, 90.0, 150.0, 199.0] {
            let now = at(l);
            assert!(now.cmple(last).all() && now.max_element() < last.max_element(), "{l}: {now} after {last}");
            last = now;
        }
        assert_eq!(at(200.0), Vec3::ZERO, "opaque at the far plane, as the view ray is");
        // The tint follows the water's hue: its strongest channel is kept most.
        let t = at(40.0);
        assert!(t.z > t.x);
        // Placed water: the ramp capped at the amount, and no tint.
        let placed = LampWater { cell: false, placed: true, amount: 0.5, ..w };
        assert!((lamp_transmission(&placed, 1000.0, 20.0) - Vec3::splat(0.5)).abs().max_element() < 1e-6);
    }

    #[test]
    fn only_the_lamps_lost_light_is_taken_from_the_bed() {
        // Nothing lost: the bed as the opaque pass drew it.
        assert_eq!(lamps_kept(Vec3::splat(1.5), Vec3::ZERO), Vec3::ONE);
        // A flash as bright as the rest of the sum, half of it lost in the water: the display
        // value goes from (rest + flash) to (rest + flash / 2), so 3/4 of it is kept.
        let kept = lamps_kept(Vec3::splat(2.0), Vec3::splat(0.5));
        assert!((kept - Vec3::splat(0.75f32.powf(2.2))).abs().max_element() < 1e-6);
        // The bed never ends up darker than the rest of its light alone, nor brighter.
        let all_lost = lamps_kept(Vec3::splat(2.0), Vec3::splat(1.0));
        assert!((all_lost - Vec3::splat(0.5f32.powf(2.2))).abs().max_element() < 1e-6);
        assert_eq!(lamps_kept(Vec3::splat(1.0), Vec3::splat(3.0)), Vec3::ZERO);
    }

    /// The shader's tint and SSR constants are the ones mirrored here.
    #[test]
    fn the_shader_takes_the_mirrored_constants() {
        let wesl = include_str!("../../../nvf-terrain/src/water.wesl");
        assert!(wesl.contains(&format!("const SHALLOW_TINT_LENGTH: f32 = {SHALLOW_TINT_LENGTH:?};")));
        assert!(wesl.contains(&format!("const SHALLOW_TINT_FLOOR: f32 = {SHALLOW_TINT_FLOOR:?};")));
        assert!(wesl.contains(&format!("const SSR_EDGE_FADE: f32 = {SSR_EDGE_FADE:?};")));
        assert!(wesl.contains(&format!("const SSR_BACK_FADE_START: f32 = {SSR_BACK_FADE_START:?};")));
        assert!(wesl.contains(&format!("const SSR_BACK_FADE_END: f32 = {SSR_BACK_FADE_END:?};")));
        assert!(wesl.contains(&format!("const SSR_FOG_DEFICIT_EPS: f32 = {SSR_FOG_DEFICIT_EPS:?};")));
        assert!(wesl.contains(&format!("@if(!{WATER_PHYSICAL_DEF}) import bevy_pbr::render::{{")));
    }

    /// The water fragment composes and validates with the lamps' loss and without it (the
    /// Physical lighting row), and only without the def reads the clustered lights.
    #[test]
    fn the_water_fragment_validates_with_and_without_the_lamps_loss() {
        let mut modules = vendored_modules();
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for (package, root) in [("nvf_assets", src.join("../nvf-assets/src")), ("nvforever", src.join("src")), ("nvforever", src.join("../nvf-terrain/src"))] {
            sources(&root, package, &root, &mut modules);
        }
        let mut defs: Vec<ShaderDefVal> = ["VERTEX_POSITIONS", "VERTEX_NORMALS", "VERTEX_UVS", "VERTEX_OUTPUT_INSTANCE_INDEX", "AVAILABLE_STORAGE_BUFFER_BINDINGS__GE_3", "VIEW_TRANSMISSION_TEXTURE", "DEPTH_PREPASS"].map(ShaderDefVal::from).to_vec();
        defs.extend([("MATERIAL_BIND_GROUP", 3), ("MAX_DIRECTIONAL_LIGHTS", 10), ("MAX_CASCADES_PER_LIGHT", 4), ("MAX_RECT_LIGHTS", 1)].map(|(d, n)| ShaderDefVal::UInt(d.into(), n)));
        // Enhanced SSR is a uniform. Cross the sun, lighting and counter defs
        // with the three depth layouts used by scene_point and hidden_by_scene.
        for sun in [false, true] {
            for physical in [false, true] {
                for seen in [false, true] {
                    let mut variant = defs.clone();
                    for (enabled, name) in [(sun, "NVF_SUN_VISIBILITY"), (physical, WATER_PHYSICAL_DEF), (seen, WATER_SEEN_BUFFER_DEF)] {
                        if enabled {
                            variant.push(name.into());
                        }
                    }
                    for layout in 0..3 {
                        let mut row = variant.clone();
                        if layout == 0 {
                            row.retain(|d| !matches!(d, ShaderDefVal::Bool(name, _) if name == "DEPTH_PREPASS"));
                        } else if layout == 2 {
                            row.push("MULTISAMPLED".into());
                        }
                        let shader = compose(&modules, "embedded://nvforever/water.wesl", &row);
                        assert!(shader.contains("reflection_variance") && shader.contains("shore_noise") && shader.contains("sample_world_reflection"));
                        assert_eq!(shader.contains("water_seen"), seen);
                        assert_eq!(shader.contains("lamps_through_water"), !physical);
                    }
                }
            }
        }
        // Android Early-Z variant (no NVF_WATER_SEEN_BUFFER): zero fragment read_write SSBO and zero discard.
        let android_wgsl = compose(&modules, "embedded://nvforever/water.wesl", &defs);
        assert!(android_wgsl.contains("lamps_through_water"), "the lamps' loss is drawn");
        assert!(!android_wgsl.contains("water_seen"), "Android Early-Z water must omit fragment read_write SSBO");
        assert!(!android_wgsl.contains("discard;"), "Android Early-Z water must emit zero OpKill discards");

        // Desktop variant (with NVF_WATER_SEEN_BUFFER): binds water_seen and keeps early
        // discard before apply_pbr_lighting so occluded desktop fragments skip lighting.
        let mut desktop_defs = defs.clone();
        desktop_defs.push(WATER_SEEN_BUFFER_DEF.into());
        let on = compose(&modules, "embedded://nvforever/water.wesl", &desktop_defs);
        assert!(on.contains("lamps_through_water"), "the lamps' loss is drawn");
        assert!(on.contains("water_seen"), "Desktop water keeps visibility counter SSBO");
        let frag_idx = on.find("fn fragment(").expect("Desktop WGSL defines fn fragment");
        let open_brace = on[frag_idx..].find('{').expect("fn fragment opening brace") + frag_idx;
        let mut depth = 0usize;
        let mut frag_end = on.len();
        for (offset, ch) in on[open_brace..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        frag_end = open_brace + offset + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        let frag_body = &on[frag_idx..frag_end];
        let discard_idx = frag_body.find("discard;").expect("Desktop variant emits discard");
        let lighting_idx = frag_body.find("apply_pbr_lighting(").expect("Desktop variant calls apply_pbr_lighting");
        assert!(discard_idx < lighting_idx, "Desktop water must keep early discard before apply_pbr_lighting");
        desktop_defs.push(WATER_PHYSICAL_DEF.into());
        let off = compose(&modules, "embedded://nvforever/water.wesl", &desktop_defs);
        assert!(!off.contains("lamps_through_water"), "the Physical row keeps the bed's lamps");

        // SSR double-fog exclusion (#8590 slice 2): validate HDR + DISTANCE_FOG, non-HDR
        // TONEMAP_IN_SHADER + DISTANCE_FOG, and no-DEPTH_PREPASS fallback.
        let mut hdr_fog_defs = desktop_defs.clone();
        hdr_fog_defs.push("DISTANCE_FOG".into());
        let hdr_fog_wgsl = compose(&modules, "embedded://nvforever/water.wesl", &hdr_fog_defs);
        assert!(hdr_fog_wgsl.contains("pbr_deficit"), "HDR path evaluates deficit fog for foreground SSR hits");

        let mut tonemap_modules = modules.clone();
        let cp_root = src.join("../vendor/bevy_core_pipeline/src");
        tonemap_modules.push((
            "embedded://bevy_core_pipeline/tonemapping.wesl".into(),
            std::fs::read_to_string(cp_root.join("tonemapping.wesl")).unwrap(),
        ));
        tonemap_modules.push((
            "embedded://bevy_core_pipeline/tonemapping/lut_bindings.wesl".into(),
            std::fs::read_to_string(cp_root.join("tonemapping/lut_bindings.wesl")).unwrap(),
        ));
        let mut tonemap_fog_defs = hdr_fog_defs.clone();
        tonemap_fog_defs.push("TONEMAP_IN_SHADER".into());
        tonemap_fog_defs.push("TONEMAP_METHOD_REINHARD".into());
        tonemap_fog_defs.push(ShaderDefVal::UInt("TONEMAPPING_LUT_TEXTURE_BINDING_INDEX".into(), 18));
        tonemap_fog_defs.push(ShaderDefVal::UInt("TONEMAPPING_LUT_SAMPLER_BINDING_INDEX".into(), 19));
        let tonemap_fog_wgsl = compose(&tonemap_modules, "embedded://nvforever/water.wesl", &tonemap_fog_defs);
        assert!(!tonemap_fog_wgsl.contains("pbr_deficit"), "TONEMAP_IN_SHADER never re-fogs already-tonemapped SSR hits");

        let no_prepass_defs: Vec<ShaderDefVal> = defs.iter().filter(|d| !matches!(d, ShaderDefVal::Bool(k, true) if k == "DEPTH_PREPASS")).cloned().collect();
        let no_prepass_wgsl = compose(&modules, "embedded://nvforever/water.wesl", &no_prepass_defs);
        assert!(no_prepass_wgsl.contains("fn ssr("), "no-prepass variant compiles clean fallback ssr()");

        // Source-level check: SSR hit is swapped after main_pass_post_lighting_processing, never
        // mixed into `sky` before it.
        let wesl = include_str!("../../../nvf-terrain/src/water.wesl").replace("\r\n", "\n");
        assert!(!wesl.contains("sky = mix(sky, traced"), "SSR hit must not mix into sky before fog");
        assert!(wesl.contains("if traced.trust > 0.0 {"), "unified post-fog SSR swap");
    }

    fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
        let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    fn ssr_trust_mirror(uh: Vec2, step: i32, steps: i32, dir_view_z: f32) -> f32 {
        let back_fade = 1.0 - smoothstep(SSR_BACK_FADE_START, SSR_BACK_FADE_END, dir_view_z);
        if back_fade <= 0.0 {
            return 0.0;
        }
        let edge = uh.x.min(1.0 - uh.x).min(uh.y.min(1.0 - uh.y));
        smoothstep(0.0, SSR_EDGE_FADE, edge) * (1.0 - smoothstep(0.6, 1.0, step as f32 / steps as f32)) * back_fade
    }

    fn ssr_fog_deficit_mirror(water_dist: f32, hit_dist: f32) -> f32 {
        let deficit = water_dist - hit_dist;
        if deficit > SSR_FOG_DEFICIT_EPS { deficit } else { 0.0 }
    }

    #[test]
    fn ssr_trust_and_fog_deficit_prevent_double_fog_and_hard_cutoffs() {
        // Center hit going away from camera has full trust at early steps.
        assert_eq!(ssr_trust_mirror(Vec2::splat(0.5), 4, 28, -0.8), 1.0);
        // Screen edges feather smoothly from 0 to 1 across SSR_EDGE_FADE.
        assert_eq!(ssr_trust_mirror(Vec2::new(0.0, 0.5), 4, 28, -0.5), 0.0);
        let mid_edge = ssr_trust_mirror(Vec2::new(0.5 * SSR_EDGE_FADE, 0.5), 4, 28, -0.5);
        assert!((mid_edge - 0.5).abs() < 1e-6, "mid_edge {mid_edge}");
        // Camera-facing reflected rays fade smoothly to 0 instead of popping at the near plane.
        assert_eq!(ssr_trust_mirror(Vec2::splat(0.5), 4, 28, SSR_BACK_FADE_START), 1.0);
        assert_eq!(ssr_trust_mirror(Vec2::splat(0.5), 4, 28, SSR_BACK_FADE_END), 0.0);
        let mid_back = ssr_trust_mirror(Vec2::splat(0.5), 4, 28, 0.5 * (SSR_BACK_FADE_START + SSR_BACK_FADE_END));
        assert!((mid_back - 0.5).abs() < 1e-6, "mid_back {mid_back}");

        // Shoreline (hit_dist == water_dist) and distant hits (hit_dist > water_dist) add zero extra fog.
        assert_eq!(ssr_fog_deficit_mirror(1500.0, 1500.0), 0.0);
        assert_eq!(ssr_fog_deficit_mirror(1500.0, 4200.0), 0.0);
        assert_eq!(ssr_fog_deficit_mirror(1500.0, 1499.5), 0.0);
        // Foreground hit closer than the water receives only the missing distance of fog.
        let deficit = ssr_fog_deficit_mirror(3000.0, 1200.0);
        assert_eq!(deficit, 1800.0);
        // Under Beer-Lambert linear aerial perspective, T(hit_dist) * T(deficit) == T(water_dist).
        let sigma = 0.0002f32;
        let t_hit = (-sigma * 1200.0).exp();
        let t_def = (-sigma * deficit).exp();
        let t_water = (-sigma * 3000.0).exp();
        assert!((t_hit * t_def - t_water).abs() < 1e-6);

        // Linear HDR post-fog swap is algebraically exact, preserving sun specular and body alpha = 0.
        let fog_lin = |c: Vec3, d: f32| {
            let t = (-sigma * d).exp();
            c * t + Vec3::new(0.4, 0.5, 0.65) * (1.0 - t)
        };
        let (sky, lit, sun, refracted) = (Vec3::new(0.3, 0.5, 0.9), Vec3::new(0.08, 0.12, 0.10), Vec3::new(4.0, 3.2, 2.0), Vec3::new(0.2, 0.18, 0.15));
        let hit_already_fogged = fog_lin(Vec3::new(0.7, 0.4, 0.2), 4200.0);
        for (fr, body_alpha, edge, trust) in [(0.6f32, 0.5f32, 1.0f32, 0.8f32), (1.0, 0.0, 1.0, 1.0), (0.35, 0.2, 0.7, 0.0)] {
            let alpha = (fr + (1.0 - fr) * body_alpha) * edge;
            let premult = (fr * (sky + sun) + (1.0 - fr) * body_alpha * lit) * edge;
            let base = fog_lin(premult / alpha.max(1e-4), 1500.0) * alpha + refracted * (1.0 - alpha);
            let swapped = (base + fr * edge * trust * (hit_already_fogged - fog_lin(sky, 1500.0))).max(Vec3::ZERO);
            let t_w = (-sigma * 1500.0).exp();
            let exact = fr * edge * ((1.0 - trust) * fog_lin(sky, 1500.0) + trust * hit_already_fogged + t_w * sun)
                + (1.0 - fr) * body_alpha * edge * fog_lin(lit, 1500.0)
                + (1.0 - alpha) * refracted;
            assert!((swapped - exact).abs().max_element() < 1e-5, "fr={fr} body={body_alpha} trust={trust}: {swapped} vs {exact}");
        }
    }
}

#[cfg(test)]
mod wet_tests {
    use super::*;

    #[test]
    fn caustic_sun_scaled_is_exact_at_one_and_scales_otherwise() {
        let mut sky = crate::sky::authored_session_sky();
        sky.climate.sunrise = (5.0, 7.0);
        sky.climate.sunset = (18.0, 20.0);
        sky.weather.colors = vec![vec![[220, 200, 180]; 4]; 10];
        sky.hour = 12.0;
        let base = caustic_sun(&sky);
        assert!(base.w > 0.0, "midday exterior sun should light caustics");
        assert_eq!(caustic_sun_scaled(&sky, 1.0), base);
        assert_eq!(caustic_sun_scaled(&sky, f32::NAN), base);
        let half = caustic_sun_scaled(&sky, 0.5);
        assert_eq!(half.truncate(), base.truncate());
        assert!((half.w - base.w * 0.5).abs() < 1e-6);
        let clamped = caustic_sun_scaled(&sky, 9.0);
        assert!((clamped.w - base.w * 3.0).abs() < 1e-6);
    }

    #[test]
    fn shot_rings_keep_the_latest_entries_and_expire_across_the_shader_clock_wrap() {
        let mut rings = ShotRings::default();
        for i in 0..=MAX_SHOT_RINGS {
            let now = 3599.0 + i as f64 * 0.1;
            let entry = nvf_play::combat::ShotWaterEntry { point: [i as f32, 1.0, 2600.0], direction: [0.6, 0.0, -0.8], receiver: 0xff01_0000 + i as u32, kind: nvf_play::combat::WaterImpact::Bullet };
            rings.push(entry, now, now as f32);
        }
        assert_eq!(rings.live.len(), MAX_SHOT_RINGS);
        let first = rings.live.front().unwrap().1;
        assert_eq!(first.point_time.xyz(), Vec3::new(1.0, 1.0, 2600.0));
        assert_eq!(first.receiver, 0xff01_0001);
        assert_eq!(first.travel, Vec2::new(0.6, 0.0));
        rings.expire(3600.41);
        assert_eq!(rings.live.front().unwrap().1.point_time.x, 3.0);
        rings.expire(3601.1);
        assert!(rings.live.is_empty());
    }

    #[test]
    fn submerged_blast_is_wider_and_lower_and_airburst_loses_lift() {
        use nvf_play::combat::SurfaceBlast;
        let surface = SurfaceBlast { radius: 600.0, depth: 0.0, reach: 250.0 };
        let on = blast_surface_scale(surface);
        let below = blast_surface_scale(SurfaceBlast { depth: 180.0, ..surface });
        let above = blast_surface_scale(SurfaceBlast { depth: -180.0, ..surface });
        assert_eq!(on, Vec2::ONE);
        assert!(below.x > on.x && below.y < on.y);
        assert!(above.x == on.x && above.y < below.y);
        assert!(blast_surface_scale(SurfaceBlast { radius: 800.0, ..surface }).x > on.x);
    }

    #[test]
    fn blast_wave_survives_following_gunfire_and_uses_its_own_lifetime() {
        use nvf_play::combat::{ShotWaterEntry, SurfaceBlast, WaterImpact};
        let mut rings = ShotRings::default();
        let blast = SurfaceBlast { radius: 200.0, depth: 80.0, reach: 250.0 };
        let entry = ShotWaterEntry { point: [12.0, 34.0, 90.0], direction: [0.0; 3], receiver: 44, kind: WaterImpact::Blast(blast) };
        rings.push(entry, 0.0, 0.0);
        for _ in 0..MAX_SHOT_RINGS {
            rings.push(ShotWaterEntry { kind: WaterImpact::HeavyEntry, ..entry }, 0.1, 0.1);
        }
        assert_eq!(rings.live.len(), MAX_SHOT_RINGS);
        rings.expire(1.4);
        assert_eq!(rings.live.len(), 1);
        let wave = rings.live[0].1;
        assert_eq!(wave.kind, BLAST_RING);
        assert_eq!(wave.receiver, 44);
        assert_eq!(wave.blast_scale, blast_surface_scale(blast));
        rings.expire(BLAST_RING_LIFETIME);
        assert!(rings.live.is_empty());
    }

    #[test]
    fn baked_current_keeps_each_layer_downstream_against_strong_wind() {
        let wind = [
            Vec4::new(0.0, 900.0, 0.01, 0.7),
            Vec4::new(500.0, 500.0, 0.002, 1.2),
            Vec4::new(-300.0, -900.0, 0.0005, 0.3),
        ];
        let current = Vec2::new(0.0, 40.0);
        for ((original, baked), pace) in wind.into_iter().zip(current_layers(wind, current)).zip(LAYER_PACE) {
            assert_eq!(baked.z, original.z);
            assert_eq!(baked.w, original.w);
            let current = current * pace;
            let physical_velocity = -baked.xy() / baked.z;
            assert!(physical_velocity.dot(current.normalize()) >= 0.6 * current.length() - 0.001);
            let wind_contribution = baked.xy() + current * baked.z;
            assert!(wind_contribution.length() <= 0.4 * current.length() * baked.z + 1e-6);
        }
    }

    #[test]
    fn still_current_preserves_original_watr_layers_exactly() {
        let wind = [Vec4::new(1.5, -2.5, 0.001, 0.7), Vec4::ZERO, Vec4::ONE];
        assert_eq!(current_layers(wind, Vec2::ZERO), wind);
        let calm = [Vec4::new(0.0, 0.0, 0.01, 0.7); 3];
        for (layer, pace) in current_layers(calm, Vec2::new(0.0, 40.0)).into_iter().zip(LAYER_PACE) {
            assert!(layer.abs_diff_eq(Vec4::new(0.0, -0.4 * pace, 0.01, 0.7), 1e-6));
        }
    }

    #[test]
    fn wet_box_is_the_dip_one_vertex_wider() {
        let mut h = vec![100.0; SIDE * SIDE];
        // A pond under 50 at columns 10-12, rows 20-21.
        for row in 20..=21 {
            for col in 10..=12 {
                h[row * SIDE + col] = 0.0;
            }
        }
        assert_eq!(wet_vertices(&h, 50.0), Some([9, 19, 13, 22]));
        assert_eq!(wet_vertices(&h, -1.0), None);
        // At the grid's edge it stays inside the grid.
        h[0] = 0.0;
        assert_eq!(wet_vertices(&h, 50.0), Some([0, 0, 13, 22]));
    }
}

#[cfg(test)]
mod distant_tests {
    use super::*;
    use crate::lod::{select_chunks, LodSettings};

    /// A swapped loaded cell is a change though the count stays; the order does not matter;
    /// the same set again is no change.
    #[test]
    fn a_swapped_loaded_cell_is_a_change() {
        let (mut seen, mut now) = (Vec::new(), Vec::new());
        assert!(!loaded_changed(&mut seen, &mut now, std::iter::empty()), "nothing loaded, nothing seen");
        assert!(loaded_changed(&mut seen, &mut now, [(1, 0), (0, 0), (0, 1)].into_iter()));
        assert_eq!(seen, vec![(0, 0), (0, 1), (1, 0)]);
        assert!(!loaded_changed(&mut seen, &mut now, [(0, 1), (1, 0), (0, 0)].into_iter()), "same cells, another order");
        assert!(loaded_changed(&mut seen, &mut now, [(0, 0), (1, 0), (-1, 1)].into_iter()), "one swapped, same count");
        assert!(loaded_changed(&mut seen, &mut now, [(-49, 3), (-49, 7)].into_iter()));
        assert!(loaded_changed(&mut seen, &mut now, [(-47, 3), (-47, 7)].into_iter()), "two swapped for two");
    }

    /// #3879: with 12 reads a frame, 40 cells not read yet take four frames, and each frame
    /// after the first visits only the cells put off, not the whole list again; cells
    /// handled without a read (known, loaded, with a plane) never use the budget.
    #[test]
    fn a_frame_after_the_budget_visits_only_the_cells_put_off() {
        let cells: Vec<(i32, i32)> = (0..50).map(|i| (i, 0)).collect();
        // Every fifth cell's surface is known already; the rest need a read.
        let mut known: std::collections::HashSet<(i32, i32)> = cells.iter().copied().filter(|c| c.0 % 5 == 0).collect();
        let mut visits = Vec::new();
        let mut walk = |list: &[(i32, i32)], known: &mut std::collections::HashSet<(i32, i32)>| {
            let mut visited = 0;
            let later = walk_with_reads(list, 12, |c, may_read| {
                visited += 1;
                if known.contains(&c) {
                    return Walked::Done;
                }
                if !may_read {
                    return Walked::Later;
                }
                known.insert(c);
                Walked::Read
            });
            visits.push(visited);
            later
        };
        let mut left = walk(&cells, &mut known);
        assert_eq!(left.len(), 40 - 12, "the known 10 and 12 read; the rest put off");
        assert_eq!(left, cells.iter().copied().filter(|c| c.0 % 5 != 0).skip(12).collect::<Vec<_>>(), "in the list's order");
        let mut frames = 1;
        while !left.is_empty() {
            left = walk(&left.clone(), &mut known);
            frames += 1;
        }
        assert_eq!(frames, 4, "40 reads at 12 a frame");
        assert_eq!(visits, vec![50, 28, 16, 4], "each later frame visits only what was put off");
        assert_eq!(known.len(), 50);
    }

    /// A chunk's cells are `x..x + l` by `y..y + l`: the range per column takes no
    /// neighbour.
    #[test]
    fn cells_under_a_chunk_are_its_footprint() {
        let candidates: BTreeSet<(i32, i32)> = [(0, 0), (3, 3), (4, 0), (0, 4), (-1, 2), (2, -1)].into_iter().collect();
        assert_eq!(cells_under(&[(4, 0, 0)], &candidates), vec![(0, 0), (3, 3)]);
        assert!(cells_under(&[], &candidates).is_empty());
    }

    /// From the hill above Goodsprings (#3055, WastelandNV's grid from (-64, -64)) the
    /// camera's cell is (-16, 1) (-65,347 / 4,096 = -15.95, 5,770 / 4,096 = 1.41); the old
    /// square of 16 × 4 + 3 = 67 cells round it ended at x = 51, while the chosen level-32
    /// chunk (32, 32, 32) (232,983 away, lod.rs `level_32_from_the_goodsprings_hill`)
    /// covers x and y 32..=63, so lakes at (60, 40) and (63, 63) get their planes. From
    /// (0, 0) the old square held (63, 63), but (32, 32, 32) is nearer than its split
    /// distance (√2 × 131,072 ≈ 185,364 < 196,608) and its quarter (16, 48, 48) starts
    /// √2 × 196,608 ≈ 278,046 away, past the 250,000 reach: no chunk covers (63, 63), so
    /// no plane. (60, 40) lies in (16, 48, 32), √(196,608² + 131,072²) ≈ 236,294 away:
    /// chosen.
    #[test]
    fn water_cells_follow_the_chosen_chunks() {
        let s = LodSettings::default();
        let candidates: BTreeSet<(i32, i32)> = [(60, 40), (63, 63), (-16, 1), (2000, 2000)].into_iter().collect();
        let sorted = |mut v: Vec<(i32, i32)>| {
            v.sort_unstable();
            v
        };
        let hill = select_chunks(Vec2::new(-65_347.0, 5_770.0), &s, (-64, -64));
        assert_eq!(sorted(cells_under(&hill, &candidates)), vec![(-16, 1), (60, 40), (63, 63)]);
        let p = Vec2::ZERO;
        let centre = select_chunks(p, &s, (0, 0));
        assert!(centre.contains(&(16, 48, 32)), "{centre:?}");
        assert!(!centre.iter().any(|&(l, x, y)| (x..x + l).contains(&63) && (y..y + l).contains(&63)), "{centre:?}");
        assert_eq!(sorted(cells_under(&centre, &candidates)), vec![(-16, 1), (60, 40)]);
        // Nothing chosen (both distances 0, or the LOD off): no water cell at all.
        let none = select_chunks(p, &LodSettings { far: 0.0, terrain_far: 0.0, ..s }, (0, 0));
        assert!(none.is_empty());
        assert!(cells_under(&none, &candidates).is_empty());
    }

    fn cell(id: u32, g: (i32, i32), data_flags: u8, water_height: Option<f32>, water_type: Option<u32>) -> fnv_world::Cell {
        fnv_world::Cell { form_id: id, grid: Some(g), data_flags, water_height, water_type, ..Default::default() }
    }

    /// Only cells with the "has water" flag, a surface height (their own or the world's
    /// default), a water type (theirs or the world's) and no No LOD Water flag are
    /// candidates; none in a world flagged No LOD Water.
    #[test]
    fn candidates_are_the_cells_with_lod_water() {
        let cells: HashMap<u32, fnv_world::Cell> = [
            cell(1, (0, 0), 2, Some(100.0), Some(0x18)),
            cell(2, (1, 0), 0, Some(100.0), Some(0x18)),
            cell(3, (2, 0), 2 | 8, Some(100.0), Some(0x18)),
            cell(4, (3, 0), 2, Some(3.4e38), None),
        ]
        .into_iter()
        .map(|c| (c.form_id, c))
        .collect();
        // Grid square (4, 0) names a cell that is not in the index.
        let grid = [((0, 0), 1), ((1, 0), 2), ((2, 0), 3), ((3, 0), 4), ((4, 0), 5)].into_iter().collect();
        let ws = fnv_world::Worldspace { default_water_height: Some(0.0), water: Some(0x18), grid, ..Default::default() };
        assert_eq!(water_candidates(&ws, &cells).into_iter().collect::<Vec<_>>(), vec![(0, 0), (3, 0)]);
        // Without the world's default height and water type, cell 4 has neither.
        let bare = fnv_world::Worldspace { default_water_height: None, water: None, ..ws.clone() };
        assert_eq!(water_candidates(&bare, &cells).into_iter().collect::<Vec<_>>(), vec![(0, 0)]);
        let no_lod_water = fnv_world::Worldspace { data_flags: 0x10, ..ws };
        assert!(water_candidates(&no_lod_water, &cells).is_empty());
    }

    /// A near cell's water is the plane `world::spawn_water` draws: No LOD Water on the
    /// cell or the worldspace takes away its distant plane ([`lod_water`]), not its own.
    #[test]
    fn near_water_keeps_no_lod_water_cells() {
        let ws = fnv_world::Worldspace { default_water_height: Some(-50.0), water: Some(0x18), ..Default::default() };
        // XCLW and XCWT of its own.
        assert_eq!(near_water_surface(&cell(1, (0, 0), 2, Some(100.0), Some(0x20)), &ws), Some((100.0, 0x20)));
        // The 3.4e38 sentinel and no XCWT: the worldspace's default height and water.
        assert_eq!(near_water_surface(&cell(2, (0, 0), 2, Some(3.4e38), None), &ws), Some((-50.0, 0x18)));
        // No "has water" flag: no water, whatever XCLW says.
        assert_eq!(near_water_surface(&cell(3, (0, 0), 0, Some(100.0), Some(0x20)), &ws), None);
        // No LOD Water on the cell (Zion Canyon's): its own plane all the same, no distant one.
        let zion = cell(4, (0, 0), 2 | 8, Some(100.0), None);
        assert_eq!(near_water_surface(&zion, &ws), Some((100.0, 0x18)));
        assert_eq!(lod_water(&zion, &ws), None);
        // No LOD Water on the worldspace (Big MT's): the same.
        let big_mt = fnv_world::Worldspace { data_flags: 0x10, ..ws.clone() };
        let plain = cell(5, (0, 0), 2, Some(100.0), Some(0x20));
        assert_eq!(near_water_surface(&plain, &big_mt), Some((100.0, 0x20)));
        assert_eq!(lod_water(&plain, &big_mt), None);
        assert_eq!(lod_water(&plain, &ws), Some((100.0, 0x20)));
        // Neither a height nor a water type to fall back on.
        let bare = fnv_world::Worldspace { default_water_height: None, water: None, ..ws };
        assert_eq!(near_water_surface(&cell(6, (0, 0), 2, None, Some(0x20)), &bare), None);
        assert_eq!(near_water_surface(&cell(7, (0, 0), 2, Some(100.0), None), &bare), None);
    }
}

#[cfg(test)]
#[path = "water_lifecycle_tests.rs"]
mod lifecycle_tests;
