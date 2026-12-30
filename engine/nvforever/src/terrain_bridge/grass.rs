//! Host systems and integration tests for nvf_terrain::grass.

pub(crate) use nvf_terrain::grass::*;
use crate::fade::CellFade;
use crate::world::{bevy_to_game, WorldData};
use bevy::camera::primitives::Aabb;
use bevy::camera::visibility::NoAutoAabb;
use bevy::ecs::lifecycle::HookContext;
use bevy::ecs::system::SystemParam;
use bevy::ecs::world::DeferredWorld;
use bevy::light::{NotShadowCaster, NvfDirectionalShadowOnly};
use bevy::mesh::MeshTag;
use bevy::prelude::*;
use bevy::tasks::{futures::check_ready, Task};
use fnv_world::grass::{load_grass, place_on, texture_grasses, Grass, GrassSettings, Plant};
use fnv_world::land::{load_land, Land, LandParts};
use fnv_world::land_surface::Surface;
use fnv_world::CELL_SIZE;
use nvf_assets::model::ModelCtx;
use nvf_play::grass_fire::GrassFires;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// A grass mesh: the plants of one type in one quadrant of a cell (on the instanced path, up
/// to 256 of them, [`split`]). Where it casts shadows
/// (Physical lighting, [`GrassCtx::take_in`]) it casts them for the sun and the moon only:
/// never for a lamp or the flashlight, with the lamp grid on or off (bevy_light
/// `NvfDirectionalShadowOnly`, engine/vendor/README.md "directional shadow only"), nor for
/// the first-person arms' shade light (player_body.rs `near_shade_casters`) [design, #6075].
#[derive(Component)]
#[require(NvfDirectionalShadowOnly)]
#[component(on_remove = release_block)]
pub struct GrassChunk {
    /// Centre (game space, world) and radius of its bounds.
    centre: Vec3,
    radius: f32,
    plants: u32,
    /// On the instanced path, its records; given back when it goes.
    block: Option<Block>,
}

#[cfg(test)]
impl GrassChunk {
    pub(crate) fn test_stub() -> Self {
        Self { centre: Vec3::ZERO, radius: 1.0, plants: 1, block: None }
    }
}

/// A chunk's entity went (with its cell): its block of records goes back to its pool.
fn release_block(mut world: DeferredWorld, ctx: HookContext) {
    let Some(block) = world.get::<GrassChunk>(ctx.entity).and_then(|c| c.block) else { return };
    if let Some(mut cache) = world.get_resource_mut::<GrassCache>() {
        if let Some(gpu) = cache.instanced.get_mut(&(block.kind, block.shape)) {
            gpu.pool.release(block.bucket, block.offset, block.plants);
        }
    }
}

#[derive(SystemParam)]
pub struct GrassCtx<'w> {
    config: Res<'w, GrassConfig>,
    cache: ResMut<'w, GrassCache>,
    materials: ResMut<'w, Assets<GrassMaterial>>,
    instanced_materials: ResMut<'w, Assets<GrassInstancedMaterial>>,
    /// Takes the instanced shapes' new buffers: `Assets<ShaderBuffer>` is the water's in
    /// the systems that take both (world.rs `stream`).
    buffers: ResMut<'w, GrassBuffers>,
    path: Res<'w, GrassPath>,
    burn: Res<'w, GrassBurn>,
    fires: Option<ResMut<'w, GrassFires>>,
}

pub struct GrassPlugin(pub GrassConfig);

impl Plugin for GrassPlugin {
    fn build(&self, app: &mut App) {
        nvf_terrain::shaders::grass(app);
        app.add_plugins(MaterialPlugin::<GrassMaterial>::default())
            .add_plugins(MaterialPlugin::<GrassInstancedMaterial>::default())
            .insert_resource(self.0)
            .init_resource::<GrassCache>()
            .init_resource::<GrassBurn>()
            .init_resource::<GrassPath>()
            .init_resource::<GrassBuffers>()
            .add_systems(Startup, choose_path)
            .add_systems(Update, (wind.after(crate::sky::update_sky), cull.after(crate::world::stream)))
            // Before the fades are applied, so the new meshes get their cell's range.
            .add_systems(Update, grow_owed.after(crate::world::stream).before(crate::fade::fade_cells).before(cull))
            // Once the frame's cells are in.
            .add_systems(PostUpdate, upload_instances);
    }
}

/// Whether a material's parameters lag the wind or the distances.
fn stale(p: &GrassParams, wind: Vec4, fade: Vec2) -> bool {
    p.wind != wind || p.motion.yz() != fade
}

/// Give a material's parameters the wind and the distances, keeping the old ones for the
/// motion vectors of the frame of the change.
fn retune(p: &mut GrassParams, wind: Vec4, fade: Vec2, frame: u32) {
    p.previous_wind = p.wind;
    p.previous_motion = p.motion;
    p.change_frame.x = frame.wrapping_add(1);
    p.wind = wind;
    p.motion.y = fade.x;
    p.motion.z = fade.y;
}

/// Give every grass material the weather's wind, as the trees get it (tree.rs `wind`),
/// and the distances it goes at (the settings page's grass distance,
/// `draw_distance.rs`): materials are only touched when these or the set of materials
/// change.
fn wind(
    sky: Res<crate::sky::SkyState>,
    config: Res<GrassConfig>,
    cache: Res<GrassCache>,
    frame: Res<bevy::diagnostic::FrameCount>,
    mut materials: ResMut<Assets<GrassMaterial>>,
    mut instanced: ResMut<Assets<GrassInstancedMaterial>>,
    mut last: Local<(Vec4, Vec2, usize)>,
) {
    let dir = crate::tree::wind_vector(&sky);
    let wind = dir.truncate().extend(wind_magnitude(dir.w));
    let fade = Vec2::new(config.fade_start, config.fade_range.max(1.0));
    let built = cache.models.len();
    if *last == (wind, fade, built) {
        return;
    }
    *last = (wind, fade, built);
    for s in cache.models.values().flatten().flat_map(|m| &m.shapes) {
        // Read first: taking the asset mutably marks it changed.
        match &s.draw {
            ShapeDraw::Merged(h) => {
                if materials.get(h).is_some_and(|m| stale(&m.extension.params, wind, fade)) {
                    if let Some(mut m) = materials.get_mut(h) {
                        retune(&mut m.extension.params, wind, fade, frame.0);
                    }
                }
            }
            ShapeDraw::Instanced(i) => {
                if instanced.get(&i.material).is_some_and(|m| stale(&m.extension.params, wind, fade)) {
                    if let Some(mut m) = instanced.get_mut(&i.material) {
                        retune(&mut m.extension.params, wind, fade, frame.0);
                    }
                }
            }
        }
    }
}

/// Grass was switched on with cells loaded that have none: grow what they are owed, a
/// cell a frame as streaming loads them.
fn grow_owed(
    mut commands: Commands,
    world: Res<WorldData>,
    mut streamer: ResMut<crate::world::Streamer>,
    owed: Query<(Entity, &GrassOwed)>,
    mut grass: GrassCtx,
    mut models: ModelCtx,
) {
    if !grass.config.enabled {
        return;
    }
    let Some((cell, &o)) = owed.iter().next() else { return };
    commands.entity(cell).remove::<GrassOwed>();
    let Some(land) = load_land(world.lo, world.schema, o.land, LandParts::ALL) else { return };
    // The surface the cell's ground is drawn on (smoothed or stored, #2149).
    let Some(surface) = world.land_surface(o.grid) else { return };
    grass.spawn(&mut commands, cell, &world, o.land, &land, &surface, o.grid, o.water, &mut models);
    if streamer.fade_secs > 0.0 {
        // The new meshes need a fade range like the cell's other meshes (fade.rs).
        streamer.fades.entry(o.grid).and_modify(CellFade::again).or_insert(CellFade::new(1.0, false));
    }
}

/// Hide the grass meshes that lie wholly beyond the grass distance (the shader has
/// lowered all their plants into the ground), or all of them while grass is switched
/// off, and count the plants.
fn cull(
    config: Res<GrassConfig>,
    mut cache: ResMut<GrassCache>,
    camera: Query<&GlobalTransform, crate::fly::WorldCamera>,
    mut chunks: Query<(&GrassChunk, &mut Visibility)>,
) {
    let Ok(cam) = camera.single() else { return };
    let eye = bevy_to_game(cam.translation());
    let reach = config.fade_start + config.fade_range;
    let (mut plants, mut near) = (0, 0);
    for (c, mut v) in &mut chunks {
        let show = config.enabled && eye.distance(c.centre) - c.radius <= reach;
        plants += c.plants as usize;
        near += if show { c.plants as usize } else { 0 };
        v.set_if_neq(if show { Visibility::Inherited } else { Visibility::Hidden });
    }
    if (cache.plants, cache.plants_in_range) != (plants, near) {
        (cache.plants, cache.plants_in_range) = (plants, near);
    }
}

impl GrassCtx<'_> {
    /// Index of a grass type in the cache (loading its record on first use).
    fn kind(&mut self, world: &WorldData, grass: u32) -> Option<usize> {
        if let Some(k) = self.cache.by_form.get(&grass) {
            return *k;
        }
        let k = load_grass(world.lo, world.schema, grass).map(|g| {
            self.cache.types.push(g);
            self.cache.types.len() - 1
        });
        if k.is_none() {
            warn!("grass {grass:08X}: no GRAS record");
        }
        self.cache.by_form.insert(grass, k);
        k
    }

    fn model(&mut self, kind: usize, models: &mut ModelCtx) -> Option<Arc<GrassModel>> {
        if let Some(m) = self.cache.models.get(&kind) {
            return m.clone();
        }
        let g = &self.cache.types[kind];
        let params = GrassParams {
            wind: Vec4::ZERO,
            motion: Vec4::new(wave_speed(g.wave_period), self.config.fade_start, self.config.fade_range.max(1.0), 0.0),
            light: Vec4::new(self.config.light.0, self.config.light.1, 0.0, 0.0),
            ..default()
        };
        let name = g.edid.clone().unwrap_or_else(|| format!("{:08X}", g.form_id));
        let mut sink = ShapeSink {
            merged: &mut self.materials,
            instanced: self.path.instanced.then_some((&mut *self.instanced_materials, &mut *self.buffers)),
            params,
            burn: &self.burn.0,
        };
        let made = match g.model.as_deref().map(model_path) {
            None => Err("no model".to_string()),
            // A panic reading a broken file counts as an error: that grass is not drawn.
            Some(path) => nvf_assets::guard::guarded(|| load_model(&path, models, &mut sink)).map_err(|e| format!("{path}: {e}")),
        };
        let made = match made {
            Ok(m) => Some(Arc::new(m)),
            Err(e) => {
                warn!("grass {name}: {e}");
                None
            }
        };
        self.cache.models.insert(kind, made.clone());
        made
    }

    /// Generate and draw the grass of one cell's landscape (`land`, the LAND record
    /// `land_id`, drawn on `surface`) under `cell` (an entity at the cell's south-west
    /// corner, game space). With grass switched off the cell is owed it ([`GrassOwed`]).
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(&mut self, commands: &mut Commands, cell: Entity, world: &WorldData, land_id: u32, land: &Land, surface: &Surface, grid: (i32, i32), water: Option<f32>, models: &mut ModelCtx) {
        if !self.config.enabled {
            commands.entity(cell).insert(GrassOwed { land: land_id, grid, water });
            return;
        }
        let t0 = std::time::Instant::now();
        self.grow(commands, cell, world, land, surface, grid, water, models);
        self.cache.build_ms += t0.elapsed().as_secs_f64() * 1000.0;
    }

    #[allow(clippy::too_many_arguments)]
    fn grow(&mut self, commands: &mut Commands, cell: Entity, world: &WorldData, land: &Land, surface: &Surface, grid: (i32, i32), water: Option<f32>, models: &mut ModelCtx) {
        let Some(seed) = self.seed(world, land, models) else { return };
        let grown = seed.grow(land, surface, grid, water);
        self.take_in(commands, cell, grid, grown, models);
    }

    /// What growing a cell's grass reads besides its landscape: the types its textures
    /// grow (their records read on first use) and those types' models (made on first use).
    /// Both need this thread, and both are kept, so later cells find them. `None`: none of
    /// the landscape's textures grows grass.
    fn seed(&mut self, world: &WorldData, land: &Land, models: &mut ModelCtx) -> Option<GrassSeed> {
        let max_types = self.config.generate.max_types_per_texture;
        let mut texture_types: HashMap<u32, Vec<usize>> = HashMap::new();
        for t in land.layers.iter().filter_map(|l| l.texture) {
            if !self.cache.texture_types.contains_key(&t) {
                // The first types named, in stored order [hypothesis, grass.md §3].
                let kinds: Vec<usize> = texture_grasses(world.lo, world.schema, t).into_iter().filter_map(|g| self.kind(world, g)).take(max_types).collect();
                self.cache.texture_types.insert(t, kinds);
            }
            texture_types.insert(t, self.cache.texture_types[&t].clone());
        }
        let kinds: HashSet<usize> = texture_types.values().flatten().copied().collect();
        if kinds.is_empty() {
            return None;
        }
        let grass_models: HashMap<usize, Arc<GrassModel>> = kinds.into_iter().filter_map(|k| Some((k, self.model(k, models)?))).collect();
        Some(GrassSeed { types: self.cache.types.clone(), texture_types, models: grass_models, settings: self.config.generate, patches: self.fires.is_some() })
    }

    /// Put a cell's grown grass under `cell`: its meshes (on the instanced path, the plants'
    /// records into their shape's pool), the grass fires' fuel, the counts.
    fn take_in(&mut self, commands: &mut Commands, cell: Entity, grid: (i32, i32), grown: Grown, models: &mut ModelCtx) {
        self.cache.plants_generated += grown.plants;
        if let Some(fires) = self.fires.as_deref_mut().filter(|_| !grown.patches.is_empty()) {
            fires.fires.add_fuel(grid, grown.patches);
        }
        let cast_shadows = nvf_assets::authored::physical_pbr();
        for part in grown.chunks {
            let child = match part {
                GrownChunk::Merged { mesh, material, chunk } => commands.spawn((Mesh3d(models.meshes.add(*mesh)),MeshMaterial3d(material), Transform::IDENTITY, chunk, ChildOf(cell))).id(),
                GrownChunk::Instanced { kind, shape, records, aabb, mut chunk } => {
                    let Some(model) = self.cache.models.get(&kind).cloned().flatten() else { continue };
                    let Some(s) = model.shapes.get(shape) else { continue };
                    let ShapeDraw::Instanced(inst) = &s.draw else { continue };
                    let Some(bucket) = bucket_for(records.len()) else { continue };
                    let gpu = self.cache.instanced.entry((kind, shape)).or_insert_with(|| ShapeGpu::new(inst.instances.clone(), s.positions.len()));
                    let mesh = gpu.bucket(bucket, s, &mut models.meshes);
                    let offset = gpu.pool.allocate(bucket, &records);
                    chunk.block = Some(Block { kind, shape, offset, bucket, plants: records.len() as u32 });
                    commands
                        .spawn((
                            Mesh3d(mesh),
                            MeshMaterial3d(inst.material.clone()),
                            MeshTag::new(offset),
                            // Mesh space is the cell's game space, as on the merged path.
                            aabb,
                            NoAutoAabb,
                            Transform::IDENTITY,
                            chunk,
                            ChildOf(cell),
                        ))
                        .id()
                }
            };
            if !cast_shadows {
                // Display-value mode: plants take the sun's shadows but cast none [chosen].
                // Under Physical lighting grass casts for the sun and the moon only, and only
                // into the first cascade (sky.rs `sun_casters_over_slice` strips GrassChunk
                // from cascades 1+); not for the first-person arms' shade light
                // (player_body.rs `near_shade_casters`), the lamps or the flashlight
                // [design, #6075].
                commands.entity(child).insert(NotShadowCaster);
            }
        }
    }

    /// [design] As [`GrassCtx::spawn`], with the placing and the meshes on a read thread
    /// (docs/design/streaming-hitches.md §3.5): what needs this thread is done here (the
    /// types and their models, [`GrassCtx::seed`]), the plants are placed and their meshes
    /// merged (or their records made) on the read pool, and [`GrassCtx::finish`] puts them
    /// under the cell when [`GrassGrowth::ready`] has them. `None`: nothing will grow (grass
    /// switched off, the cell owed it as in `spawn`; or no texture of the landscape grows any).
    #[allow(clippy::too_many_arguments)]
    pub fn begin(&mut self, commands: &mut Commands, cell: Entity, world: &WorldData, land_id: u32, land: Land, surface: Surface, grid: (i32, i32), water: Option<f32>, models: &mut ModelCtx) -> Option<GrassGrowth> {
        if !self.config.enabled {
            commands.entity(cell).insert(GrassOwed { land: land_id, grid, water });
            return None;
        }
        let t0 = std::time::Instant::now();
        let seed = self.seed(world, &land, models);
        self.cache.build_ms += t0.elapsed().as_secs_f64() * 1000.0;
        let seed = seed?;
        let task = nvf_assets::read_pool::read_pool().spawn(async move { seed.grow(&land, &surface, grid, water) });
        Some(GrassGrowth { task, grid })
    }

    /// The grass [`GrassCtx::begin`] started, grown: under its cell.
    pub fn finish(&mut self, commands: &mut Commands, cell: Entity, grid: (i32, i32), grown: Grown, models: &mut ModelCtx) {
        let t0 = std::time::Instant::now();
        self.take_in(commands, cell, grid, grown, models);
        self.cache.build_ms += t0.elapsed().as_secs_f64() * 1000.0;
    }
}

/// What a cell's grass grows from, besides its landscape ([`GrassCtx::seed`]): owned, so
/// the growing can run on a read thread.
struct GrassSeed {
    types: Vec<Grass>,
    /// LTEX FormID → indices into `types`, for the landscape's own textures.
    texture_types: HashMap<u32, Vec<usize>>,
    models: HashMap<usize, Arc<GrassModel>>,
    settings: GrassSettings,
    /// The grass fires want the patches the plants stand on.
    patches: bool,
}

/// One grass mesh of a cell, grown: merged, or (instanced) its plants' records, for the
/// main thread to put into its shape's pool.
enum GrownChunk {
    Merged { mesh: Box<Mesh>, material: Handle<GrassMaterial>, chunk: GrassChunk },
    Instanced { kind: usize, shape: usize, records: Vec<Record>, aabb: Aabb, chunk: GrassChunk },
}

/// A cell's grass, grown: the plants placed and their meshes made, by quadrant and type.
pub struct Grown {
    plants: usize,
    /// The grass fires' fuel: the patches the plants stand on, at the lowest plant's ground.
    patches: HashMap<nvf_play::grass_fire::Key, f32>,
    chunks: Vec<GrownChunk>,
}

/// A cell's grass being grown on a read thread ([`GrassCtx::begin`]).
pub struct GrassGrowth {
    task: Task<Grown>,
    pub grid: (i32, i32),
}

impl std::fmt::Debug for GrassGrowth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "GrassGrowth({}, {})", self.grid.0, self.grid.1)
    }
}

impl GrassGrowth {
    /// The grown grass, once the read thread is done with it.
    pub fn ready(&mut self) -> Option<Grown> {
        check_ready(&mut self.task)
    }
}

impl GrassSeed {
    /// Place the plants on `land` (drawn on `surface`, grid square `grid`) and make their
    /// meshes or records. Reads nothing but its arguments.
    fn grow(&self, land: &Land, surface: &Surface, grid: (i32, i32), water: Option<f32>) -> Grown {
        let plants = place_on(land, surface, grid, water, &self.types, &self.texture_types, &self.settings);
        let mut grown = Grown { plants: plants.len(), patches: HashMap::new(), chunks: Vec::new() };
        if plants.is_empty() {
            return grown;
        }
        let origin = Vec3::new(grid.0 as f32 * CELL_SIZE, grid.1 as f32 * CELL_SIZE, 0.0);
        if self.patches {
            for p in &plants {
                let at = origin + Vec3::from_array(p.position);
                let z = grown.patches.entry(nvf_play::grass_fire::key(at.x, at.y)).or_insert(at.z);
                *z = z.min(at.z);
            }
        }
        // By quadrant and type: smaller meshes to cull and to leave out beyond the distance.
        let mut groups: HashMap<(usize, usize), Vec<&Plant>> = HashMap::new();
        for p in &plants {
            let q = usize::from(p.position[0] >= CELL_SIZE / 2.0) + 2 * usize::from(p.position[1] >= CELL_SIZE / 2.0);
            groups.entry((q, p.kind)).or_default().push(p);
        }
        for ((_, kind), group) in groups {
            let Some(model) = self.models.get(&kind) else { continue };
            let fit_to_slope = self.types[kind].fit_to_slope;
            for (index, shape) in model.shapes.iter().enumerate() {
                match &shape.draw {
                    ShapeDraw::Merged(material) => {
                        let (mesh, lo, hi) = merged_mesh(shape, &group, fit_to_slope);
                        let chunk = GrassChunk { centre: origin + (lo + hi) / 2.0, radius: (hi - lo).length() / 2.0, plants: group.len() as u32, block: None };
                        grown.chunks.push(GrownChunk::Merged { mesh: Box::new(mesh), material: material.clone(), chunk });
                    }
                    ShapeDraw::Instanced(_) => {
                        for (range, _) in split(group.len()) {
                            let part = &group[range];
                            let records = part.iter().map(|p| plant_record(p, fit_to_slope)).collect();
                            let (lo, hi) = part.iter().map(|p| plant_bounds(shape, p, fit_to_slope)).fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(lo, hi), (a, b)| (lo.min(a), hi.max(b)));
                            let chunk = GrassChunk { centre: origin + (lo + hi) / 2.0, radius: (hi - lo).length() / 2.0, plants: part.len() as u32, block: None };
                            grown.chunks.push(GrownChunk::Instanced { kind, shape: index, records, aabb: Aabb::from_min_max(lo, hi), chunk });
                        }
                    }
                }
            }
        }
        grown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plant(position: [f32; 3], normal: [f32; 3]) -> Plant {
        Plant { kind: 0, position, normal, yaw: 0.0, scale: [1.0, 2.0], shade: 1.0 }
    }

    fn shape(positions: Vec<Vec3>, uvs: Vec<[f32; 2]>, colors: Vec<[f32; 4]>, indices: Vec<u32>) -> GrassShape {
        let max_height = positions.iter().fold(0.0f32, |m, p| m.max(p.z)).max(6.0);
        let (foot_radius, low, high) = extent(&positions);
        GrassShape { positions, max_height, foot_radius, low, high, uvs, colors, indices, draw: ShapeDraw::Merged(Handle::default()) }
    }

    #[test]
    fn the_way_to_the_foot_packs_exactly() {
        let unpack = |v: f32| ((v / 2048.0).floor() - 1024.0, v - (v / 2048.0).floor() * 2048.0 - 1024.0);
        assert_eq!(unpack(pack_foot(-37.4, 112.6)), (-37.0, 113.0));
        assert_eq!(unpack(pack_foot(0.0, 0.0)), (0.0, 0.0));
        assert_eq!(unpack(pack_foot(5000.0, -5000.0)), (1023.0, -1023.0));
    }

    #[test]
    fn model_paths() {
        assert_eq!(model_path("Landscape\\Grass\\GrassWasteland05.NIF"), "meshes\\landscape\\grass\\grasswasteland05.nif");
        assert_eq!(model_path("meshes/landscape/grass/a.nif"), "meshes\\landscape\\grass\\a.nif");
    }

    #[test]
    fn wave_and_wind() {
        // 60 waves a minute: one a second.
        assert!((wave_speed(60.0) - std::f32::consts::TAU).abs() < 1e-5);
        assert_eq!(wave_speed(-3.0), 0.0);
        assert_eq!(wind_magnitude(0.0), 5.0);
        assert_eq!(wind_magnitude(1.0), 125.0);
        assert_eq!(wind_magnitude(7.0), 125.0);
    }

    #[test]
    fn plants_stand_on_their_spot_and_lean_with_the_slope() {
        // Level ground: the model's up stays up, scaled by the height scale.
        let t = plant_transform(&plant([10.0, 20.0, 30.0], [0.0, 0.0, 1.0]), true);
        assert!((t.transform_point3(Vec3::new(0.0, 0.0, 5.0)) - Vec3::new(10.0, 20.0, 40.0)).length() < 1e-4);
        // A slope facing east: the model's up follows the ground's normal.
        let n = Vec3::new(1.0, 0.0, 1.0).normalize();
        let t = plant_transform(&plant([0.0; 3], n.to_array()), true);
        assert!((t.transform_vector3(Vec3::Z).normalize() - n).length() < 1e-4);
        let t = plant_transform(&plant([0.0; 3], n.to_array()), false);
        assert!((t.transform_vector3(Vec3::Z).normalize() - Vec3::Z).length() < 1e-4);
    }

    #[test]
    fn merged_mesh_copies_the_shape_per_plant() {
        let shape = shape(
            vec![Vec3::ZERO, Vec3::X, Vec3::new(0.0, 0.0, 10.0)],
            vec![[0.0, 1.0], [1.0, 1.0], [0.5, 0.0]],
            vec![[0.5, 0.5, 0.5, 0.0], [0.5, 0.5, 0.5, 0.0], [1.0, 1.0, 1.0, 0.15]],
            vec![0, 1, 2],
        );
        assert_eq!(shape.max_height, 10.0);
        let (a, b) = (plant([0.0, 0.0, 100.0], [0.0, 0.0, 1.0]), plant([500.0, 0.0, 50.0], [0.0, 0.0, 1.0]));
        let b = Plant { yaw: std::f32::consts::FRAC_PI_2, ..b };
        let (mesh, lo, hi) = merged_mesh(&shape, &[&a, &b], true);
        assert_eq!(mesh.count_vertices(), 6);
        assert_eq!(mesh.indices().map(|i| i.iter().collect::<Vec<_>>()), Some(vec![0, 1, 2, 3, 4, 5]));
        assert!((lo - Vec3::new(0.0, 0.0, 50.0)).length() < 1e-4 && (hi - Vec3::new(500.0, 1.0, 120.0)).length() < 1e-4, "{lo} {hi}");
        // The tip: sway weight from the vertex alpha, height above the foot (10 × scale 2).
        let Some(bevy::mesh::VertexAttributeValues::Float32x2(uv_b)) = mesh.attribute(Mesh::ATTRIBUTE_UV_1) else { panic!("no UV_1") };
        assert_eq!(uv_b[5], [0.15, 20.0]);
        assert_eq!(uv_b[3], [0.0, 0.0]);
        // Every vertex has the ground's normal.
        let Some(bevy::mesh::VertexAttributeValues::Float32x3(normals)) = mesh.attribute(Mesh::ATTRIBUTE_NORMAL) else { panic!("no normals") };
        assert!(normals.iter().all(|n| *n == [0.0, 0.0, 1.0]));
    }

    #[test]
    fn grass_canopy_normals_stand_at_the_root_and_tilt_out_at_the_tips() {
        let foot = Vec3::ZERO;
        let ground = Vec3::Z;
        let base_n = grass_canopy_normal(Vec3::new(2.0, 0.0, 0.0), foot, ground, 20.0, 10.0);
        let tip_n = grass_canopy_normal(Vec3::new(10.0, 0.0, 20.0), foot, ground, 20.0, 10.0);
        assert!(base_n.z > 0.9, "base stays nearly upright: {base_n:?}");
        assert!(tip_n.x > base_n.x && tip_n.x > 0.7, "outer tips tilt strongly outward: {tip_n:?}");
        let slope = Vec3::new(0.4, 0.0, 1.0).normalize();
        let slope_foot_n = grass_canopy_normal(foot, foot, slope, 20.0, 10.0);
        assert!((slope_foot_n - slope).length() < 1e-5, "foot normal follows slope: {slope_foot_n:?} vs {slope:?}");
    }

    #[test]
    fn chunks_take_the_smallest_bucket_and_large_groups_split() {
        assert_eq!(bucket_for(0), None);
        assert_eq!(bucket_for(1), Some(0));
        assert_eq!(bucket_for(16), Some(0));
        assert_eq!(bucket_for(17), Some(1));
        assert_eq!(bucket_for(256), Some(4));
        assert_eq!(bucket_for(257), None);
        let sizes = |n: usize| split(n).map(|(r, b)| (r.start, r.end, BUCKETS[b])).collect::<Vec<_>>();
        assert_eq!(sizes(1), vec![(0, 1, 16)]);
        assert_eq!(sizes(16), vec![(0, 16, 16)]);
        assert_eq!(sizes(17), vec![(0, 17, 32)]);
        assert_eq!(sizes(256), vec![(0, 256, 256)]);
        assert_eq!(sizes(257), vec![(0, 256, 256), (256, 257, 16)]);
        assert_eq!(sizes(600), vec![(0, 256, 256), (256, 512, 256), (512, 600, 128)]);
        assert_eq!(sizes(0), vec![]);
    }

    #[test]
    fn the_pool_hands_out_reuses_and_zeroes_blocks() {
        let mut pool = RecordPool::default();
        let r = |v: f32| [v; RECORD_FLOATS];
        // A first block of 16 for 3 plants: the rest are "no plant" records.
        let a = pool.allocate(0, &[r(1.0), r(2.0), r(3.0)]);
        assert_eq!(a, 0);
        assert_eq!(pool.records.len(), MIN_RECORDS);
        assert_eq!(pool.records[2], r(3.0));
        assert!(pool.records[3..16].iter().all(|x| *x == r(0.0)));
        assert_eq!((pool.plants, pool.dirty), (3, true));
        // Blocks follow one another; the buffer doubles when it runs out.
        let b = pool.allocate(4, &[r(5.0); 200]);
        assert_eq!(b, 16);
        assert_eq!(pool.records.len(), 512);
        // A freed block is taken again by its bucket, and its old plants are cleared.
        pool.release(0, a, 3);
        assert_eq!(pool.plants, 200);
        let c = pool.allocate(1, &[r(7.0)]);
        assert_eq!(c, 272, "another bucket does not take the freed block of 16");
        let d = pool.allocate(0, &[r(9.0)]);
        assert_eq!(d, a);
        assert_eq!(pool.records[0], r(9.0));
        assert!(pool.records[1..16].iter().all(|x| *x == r(0.0)));
        assert_eq!(pool.plants, 202);
    }

    #[test]
    fn a_bucket_mesh_names_the_plant_and_the_vertex() {
        let mesh = bucket_mesh(3, &[0, 1, 2, 2, 1, 0], 16);
        let Some(bevy::mesh::VertexAttributeValues::Uint32(packed)) = mesh.attribute(ATTRIBUTE_GRASS_VERTEX) else { panic!("no grass vertex attribute") };
        assert_eq!(packed.len(), 48);
        assert_eq!(&packed[..4], &[0, 1, 2, 1 << 16]);
        assert_eq!(packed[47], (15 << 16) | 2);
        let idx: Vec<usize> = mesh.indices().expect("indices").iter().collect();
        assert_eq!(idx.len(), 96);
        assert_eq!(&idx[..12], &[0, 1, 2, 2, 1, 0, 3, 4, 5, 5, 4, 3]);
        assert_eq!(&idx[90..], &[45, 46, 47, 47, 46, 45]);
        assert!(mesh.attribute(Mesh::ATTRIBUTE_POSITION).is_none());
    }

    #[test]
    fn a_plant_record_holds_its_spot_turn_scales_and_shade() {
        let p = Plant { kind: 0, position: [1.0, 2.0, 3.0], normal: [0.0, 0.0, 2.0], yaw: std::f32::consts::FRAC_PI_3, scale: [1.5, 0.75], shade: 0.5 };
        let r = plant_record(&p, true);
        assert_eq!(&r[..3], &[1.0, 2.0, 3.0]);
        assert!((r[3] - shade_colour(0.5)).abs() < 1e-6);
        assert_eq!(&r[4..7], &[0.0, 0.0, 1.0], "the normal is made unit");
        assert_eq!(r[7], 1.5);
        assert!((r[8] - 0.5).abs() < 1e-6 && (r[9] - 3f32.sqrt() / 2.0).abs() < 1e-6, "cos and sin of the yaw");
        assert_eq!((r[10], r[11]), (0.75, 1.0));
        assert_eq!(plant_record(&p, false)[11], 0.0);
    }

    /// grass.wesl `lean_onto`: the rotation that takes +Z onto `n` (unit), applied to `v`.
    fn lean_onto(n: Vec3, v: Vec3) -> Vec3 {
        let c = n.z;
        if c < -0.9999 {
            return Vec3::new(-v.x, v.y, -v.z);
        }
        let a = Vec3::new(-n.y, n.x, 0.0);
        v * c + a.cross(v) + a * (a.dot(v) / (1.0 + c))
    }

    /// grass.wesl's instanced vertex position (cell space) from a record and a model vertex.
    fn shader_position(r: &Record, v: Vec3) -> Vec3 {
        let scaled = Vec3::new(v.x * r[7], v.y * r[7], v.z * r[10]);
        let (cos, sin) = (r[8], r[9]);
        let mut turned = Vec3::new(cos * scaled.x - sin * scaled.y, sin * scaled.x + cos * scaled.y, scaled.z);
        if r[11] > 0.5 {
            turned = lean_onto(Vec3::new(r[4], r[5], r[6]), turned);
        }
        Vec3::new(r[0], r[1], r[2]) + turned
    }

    #[test]
    fn the_shaders_lean_is_the_rotation_arc() {
        for n in [Vec3::Z, Vec3::new(1.0, 0.0, 1.0), Vec3::new(-0.3, 0.8, 0.5), Vec3::new(0.2, -0.1, 0.97), Vec3::new(0.9, 0.4, 0.1), Vec3::new(0.0, 1.0, 0.0)] {
            let n = n.normalize();
            let q = Quat::from_rotation_arc(Vec3::Z, n);
            for v in [Vec3::X, Vec3::Y, Vec3::Z, Vec3::new(3.0, -2.0, 7.0)] {
                let (a, b) = (lean_onto(n, v), q * v);
                assert!((a - b).length() < 1e-4 * v.length().max(1.0), "{n} {v}: {a} vs {b}");
            }
        }
    }

    #[test]
    fn the_shaders_plant_transform_matches_the_cpus() {
        let model = [Vec3::ZERO, Vec3::new(3.0, -1.0, 2.0), Vec3::new(-4.0, 2.5, 11.0), Vec3::new(0.5, 0.5, -1.0)];
        for fit in [false, true] {
            for p in [
                Plant { kind: 0, position: [10.0, 20.0, 30.0], normal: [0.3, -0.2, 0.9], yaw: 1.1, scale: [1.3, 0.8], shade: 1.0 },
                Plant { kind: 0, position: [-5.0, 2.0, 0.0], normal: [0.0, 0.0, 1.0], yaw: -2.7, scale: [0.6, 1.9], shade: 1.0 },
            ] {
                let t = plant_transform(&p, fit);
                let r = plant_record(&p, fit);
                for v in model {
                    let (a, b) = (shader_position(&r, v), t.transform_point3(v));
                    assert!((a - b).length() < 1e-3, "{fit} {v}: {a} vs {b}");
                }
            }
        }
    }

    #[test]
    fn plant_bounds_hold_every_vertex() {
        let s = shape(
            vec![Vec3::new(0.0, 0.0, -1.0), Vec3::new(6.0, -2.0, 4.0), Vec3::new(-3.0, 5.0, 14.0), Vec3::new(1.0, 1.0, 9.0)],
            vec![[0.0; 2]; 4],
            vec![[1.0; 4]; 4],
            vec![0, 1, 2, 1, 2, 3],
        );
        for fit in [false, true] {
            for p in [
                Plant { kind: 0, position: [100.0, 50.0, 7.0], normal: [0.5, 0.2, 0.8], yaw: 0.7, scale: [1.4, 1.2], shade: 1.0 },
                Plant { kind: 0, position: [0.0, 0.0, 0.0], normal: [-0.6, 0.0, 0.8], yaw: 4.0, scale: [0.5, 2.0], shade: 1.0 },
            ] {
                let (lo, hi) = plant_bounds(&s, &p, fit);
                let t = plant_transform(&p, fit);
                for v in &s.positions {
                    let w = t.transform_point3(*v);
                    assert!(w.cmpge(lo - 1e-3).all() && w.cmple(hi + 1e-3).all(), "{fit}: {w} outside {lo}..{hi}");
                }
            }
        }
    }

    #[test]
    fn model_vertices_become_records() {
        let r = proto_records(&[Vec3::new(1.0, 2.0, 3.0)], &[[0.25, 0.75]], &[[0.1, 0.2, 0.3, 0.4]]);
        assert_eq!(r, vec![[1.0, 2.0, 3.0, 0.4, 0.25, 0.75, 0.0, 0.0, 0.1, 0.2, 0.3, 0.0]]);
    }

    #[test]
    fn the_instanced_path_needs_vertex_storage_and_no_gl() {
        assert_eq!(instanced_check(false, false, true, 8), Ok(()));
        assert!(instanced_check(true, false, true, 8).is_err());
        assert!(instanced_check(false, true, true, 8).is_err());
        assert!(instanced_check(false, false, false, 8).is_err());
        assert!(instanced_check(false, false, true, 4).is_err());
    }

    #[test]
    fn instanced_defs_match_the_merged_meshes_attributes() {
        let main = instanced_defs(false, false, false);
        for d in ["GRASS_INSTANCED", "VERTEX_POSITIONS", "VERTEX_NORMALS", "VERTEX_UVS", "VERTEX_UVS_A", "VERTEX_UVS_B", "VERTEX_COLORS"] {
            assert!(main.contains(&d), "{d}");
        }
        assert!(!instanced_defs(true, false, false).contains(&"VERTEX_NORMALS"), "a depth prepass reads no normals");
        assert!(instanced_defs(true, true, false).contains(&"VERTEX_NORMALS"));
        assert!(instanced_defs(true, false, true).contains(&"GRASS_TUFT_NORMALS"));
    }
}
