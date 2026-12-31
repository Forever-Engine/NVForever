//! SpeedTree trees (TREE references): geometry generated from the `.spt` parameters by
//! `fnv_spt::speedtree4` (docs/spec-notes/speedtree.md §5), scaled by `.spt` tag `2006`
//! (`10.0 * size`, falling back to BNAM/OBND when absent).
//! Branches use [`BarkMaterial`] with the bark texture; leaf cards use [`LeafMaterial`],
//! which turns every card towards the camera. Both move in the wind (tree.wesl).

use bevy::asset::embedded_asset;
use bevy::camera::primitives::Aabb;
use bevy::camera::visibility::NoAutoAabb;
use bevy::ecs::system::SystemParam;
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{ExtendedMaterial, MaterialExtension, MaterialExtensionKey, MaterialExtensionPipeline};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, RenderPipelineDescriptor, SpecializedMeshPipelineError};
use bevy::shader::ShaderRef;
use nvf_assets::model::ModelCtx;
use std::collections::HashMap;
use std::sync::Arc;

use crate::world::WorldData;

pub type LeafMaterial = ExtendedMaterial<StandardMaterial, LeafCards>;
pub type BarkMaterial = ExtendedMaterial<StandardMaterial, BarkWind>;
/// Distant tree billboards (treelod.rs).
pub type BillboardMaterial = ExtendedMaterial<StandardMaterial, TreeBillboards>;

const SHADER: &str = "embedded://nvforever/tree.wesl";

/// Alpha-test cutoff (128/255) for two-sided SpeedTree frond strip meshes.
const FROND_ALPHA_CUTOFF: f32 = 128.0 / 255.0;
/// Alpha-test cutoff for double-sided SpeedTree leaf cards.
const LEAF_ALPHA_CUTOFF: f32 = 0.42;

/// Wind direction in game space (degrees from +x towards +y): where the wind blows to.
/// The records give none [observed: WTHR DATA has a wind speed but no direction], so it
/// is fixed: 120°, north-north-west (330° clockwise from north), where the original's
/// tumbleweeds rolled around Goodsprings [observed: o27_tumble 2026-11-06, 308–357°;
/// docs/spec-notes/wind.md]. Was 30° [chosen] until then.
const WIND_DIRECTION_DEG: f32 = 120.0;

pub use nvf_shader_types::WindParams;

/// Leaf cards: camera-facing, rocking and rustling (vertex shaders of the main pass and
/// the prepass, so depth and shadows match).
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
pub struct LeafCards {
    #[uniform(100)]
    pub wind: WindParams,
}

/// Bark: rocking with the leaves.
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
pub struct BarkWind {
    #[uniform(100)]
    pub wind: WindParams,
}

/// Distant tree billboards (treelod.rs): upright cards turned about the vertical towards
/// the camera by the vertex shader (tree.wesl `TREE_BILLBOARD`). They stand still: the
/// wind uniform stays zero.
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
pub struct TreeBillboards {
    #[uniform(100)]
    pub wind: WindParams,
}

impl MaterialExtension for TreeBillboards {
    fn vertex_shader() -> ShaderRef {
        SHADER.into()
    }
    fn prepass_vertex_shader() -> ShaderRef {
        SHADER.into()
    }
    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }
    fn specialize(
        _: &MaterialExtensionPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _: &MeshVertexBufferLayoutRef,
        key: MaterialExtensionKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        descriptor.vertex.shader_defs.push("TREE_BILLBOARD".into());
        // Billboards crossfade with the cells whose trees they stand in for (treelod.rs).
        nvf_assets::fade_prepass(descriptor, key.mesh_key);
        nvf_assets::enable_foliage_canopy(descriptor);
        nvf_assets::soft_edges(descriptor, key.mesh_key);
        nvf_assets::ambient_occlusion_opt_out(descriptor);
        Ok(())
    }
}

impl MaterialExtension for LeafCards {
    fn vertex_shader() -> ShaderRef {
        SHADER.into()
    }
    fn prepass_vertex_shader() -> ShaderRef {
        SHADER.into()
    }
    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }
    fn specialize(
        _: &MaterialExtensionPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _: &MeshVertexBufferLayoutRef,
        key: MaterialExtensionKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        descriptor.vertex.shader_defs.push("TREE_LEAVES".into());
        if key.mesh_key.contains(bevy::pbr::MeshPipelineKey::UNCLIPPED_DEPTH_ORTHO) {
            descriptor.vertex.shader_defs.push("TREE_SUN_SHADOW".into());
        }
        // Trees fade in and out with their cells (fade.rs).
        nvf_assets::fade_prepass(descriptor, key.mesh_key);
        nvf_assets::enable_foliage_canopy(descriptor);
        nvf_assets::soft_edges(descriptor, key.mesh_key);
        // Baked interior crown shading carries leaf AO; opt out of screen-space AO so
        // dense leaf crowns are not double-darkened or shimmering.
        nvf_assets::ambient_occlusion_opt_out(descriptor);
        // The sun's shadow from outside the crown: the cards receive none (`spawn`).
        if !descriptor.vertex.shader_defs.contains(&"PREPASS_PIPELINE".into()) {
            if let Some(fragment) = descriptor.fragment.as_mut() {
                fragment.shader_defs.push("NVF_CROWN_SHADOW".into());
            }
        }
        Ok(())
    }
}

impl MaterialExtension for BarkWind {
    fn vertex_shader() -> ShaderRef {
        SHADER.into()
    }
    fn prepass_vertex_shader() -> ShaderRef {
        SHADER.into()
    }
    fn specialize(
        _: &MaterialExtensionPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _: &MeshVertexBufferLayoutRef,
        key: MaterialExtensionKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        descriptor.vertex.shader_defs.push("TREE_BARK".into());
        // Trees fade in and out with their cells (fade.rs).
        nvf_assets::fade_prepass(descriptor, key.mesh_key);
        nvf_assets::depth_equal(descriptor, key.mesh_key);
        Ok(())
    }
}

pub struct TreePlugin;

impl Plugin for TreePlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "tree.wesl");
        app.add_plugins((
            MaterialPlugin::<LeafMaterial>::default(),
            MaterialPlugin::<BarkMaterial>::default(),
            MaterialPlugin::<BillboardMaterial>::default(),
        ))
            .init_resource::<TreeCache>()
            .add_systems(Update, wind.after(crate::sky::update_sky))
            .add_systems(PostUpdate, (order_leaves, update_bark_lod).after(bevy::transform::TransformSystems::Propagate));
    }
}

/// The CNAM rock and rustle speeds as angular speeds (rad/s) [tuned by eye:
/// WastelandShrub01 (rock 0.07, rustle 0.35) rocks about every 4 s and rustles about
/// once a second; trees with 1.0 and 1.0 about twice as fast]. Non-finite or huge
/// values are sanitized so GPU wind uniforms remain finite. How far trees move is
/// set in tree.wesl.
fn angular_speeds(rock: f32, rustle: f32) -> (f32, f32) {
    let sanitize = |v: f32| if v.is_finite() { v.clamp(0.0, 100.0) } else { 0.0 };
    let tau = std::f32::consts::TAU;
    (tau * (0.2 + 0.6 * sanitize(rock)), tau * (0.5 + 1.5 * sanitize(rustle)))
}

/// The weather's wind as drawn: xyz its direction (Bevy world space, horizontal, unit), w its
/// strength 0-1 (WTHR DATA wind speed / 255, faded with the drawn weather fade, `sky::Look`;
/// none indoors). Also the grass's, the dust's and every drawn thing's wind (grass.rs).
pub fn wind_vector(sky: &crate::sky::SkyState) -> Vec4 {
    wind_vector_by(sky, sky.look.prev.as_ref(), sky.look.fade)
}

/// [`wind_vector`] faded with the game's weather fade: the tumbleweeds' wind (tumble.rs), which
/// is physics, not a picture, and may run up to 90 s ahead of the drawn wind in a stretched fade
/// [design, #5492: the pull request author's decisions, 15 Dec 2026, after the maintainer's decision on #8079].
pub fn game_wind_vector(sky: &crate::sky::SkyState) -> Vec4 {
    wind_vector_by(sky, sky.prev.as_ref(), sky.fade)
}

/// The weather's wind with its speed faded from `prev` at `fade`.
fn wind_vector_by(sky: &crate::sky::SkyState, prev: Option<&fnv_world::sky::Weather>, fade: f32) -> Vec4 {
    if let Some(wind_game) = sky.codemod_override.as_deref().and_then(|o| o.wind_vector_game) {
        if sky.interior.is_some() {
            return Vec4::new(1.0, 0.0, 0.0, 0.0);
        }
        // Game (x, y) -> Bevy (x, 0, -y); normalize direction and scale strength to 0..1.
        let horiz = Vec3::new(wind_game[0], 0.0, -wind_game[1]);
        let speed = horiz.length();
        let dir = if speed.is_finite() && speed > 1e-4 { horiz / speed } else { Vec3::X };
        let strength = if speed.is_finite() { (speed / 200.0).clamp(0.0, 1.0) } else { 0.0 };
        return dir.extend((strength * 1000.0).round() / 1000.0);
    }
    let speed = |w: &fnv_world::sky::Weather| w.wind_speed as f32 / 255.0;
    let now = speed(&sky.weather);
    let strength = match prev {
        Some(p) => speed(p) + (now - speed(p)) * fade.clamp(0.0, 1.0),
        None => now,
    };
    let strength = if sky.interior.is_some() { 0.0 } else { strength };
    // A script's direction (SetWindDirection) in place of the fixed one.
    let a = sky.script_wind.unwrap_or(WIND_DIRECTION_DEG).to_radians();
    // Game (x, y, z) is Bevy (x, z, -y).
    // Steps of 1/1000 so a weather fade touches the materials a few hundred times at most.
    Vec3::new(a.cos(), 0.0, -a.sin()).extend((strength * 1000.0).round() / 1000.0)
}

/// Give every tree material the weather's wind ([`wind_vector`]). Materials are only touched when the wind or the set of
/// trees changes: a changed material is prepared again with every entity drawn with it,
/// which every frame cost a third of the frame rate while cells streamed [observed].
fn wind(
    sky: Res<crate::sky::SkyState>,
    cache: Res<TreeCache>,
    frame: Res<bevy::diagnostic::FrameCount>,
    mut leaves: ResMut<Assets<LeafMaterial>>,
    mut bark: ResMut<Assets<BarkMaterial>>,
    mut last: Local<(Vec4, usize)>,
) {
    let dir = wind_vector(&sky);
    let built = cache.0.len();
    if *last == (dir, built) {
        return;
    }
    *last = (dir, built);
    let set = |w: &mut WindParams| {
        w.previous_wind = w.wind;
        w.change_frame.x = frame.0.wrapping_add(1);
        w.wind = dir;
    };
    for v in cache.0.values().flatten() {
        for p in &v.parts {
            match &p.material {
                PartMaterial::Bark(h) => {
                    // Read first: taking the asset mutably marks it changed.
                    if bark.get(h).is_some_and(|m| m.extension.wind.wind != dir) {
                        if let Some(mut m) = bark.get_mut(h) {
                            set(&mut m.extension.wind);
                        }
                    }
                }
                PartMaterial::Leaves(h) => {
                    // Read first: taking the asset mutably marks it changed.
                    if leaves.get(h).is_some_and(|m| m.extension.wind.wind != dir) {
                        if let Some(mut m) = leaves.get_mut(h) {
                            set(&mut m.extension.wind);
                        }
                    }
                }
            }
        }
    }
}

#[derive(Clone)]
pub enum PartMaterial {
    Bark(Handle<BarkMaterial>),
    Leaves(Handle<LeafMaterial>),
}

#[derive(Clone)]
pub struct TreePart {
    pub mesh: Handle<Mesh>,
    pub material: PartMaterial,
    /// Bounds in the tree's own space (leaf cards included).
    pub aabb: Aabb,
    /// Leaf cards: the same cards in each draw order ([`LeafOrder`]); `mesh` is the first.
    pub leaf_orders: Option<Arc<[Handle<Mesh>; LEAF_ORDERS]>>,
    /// Optional discrete bark LOD 1 mesh (`9008` MinVol) and camera switch distance.
    pub bark_lod1: Option<(Handle<Mesh>, f32)>,
}

/// Headings around the trunk that leaf cards have a draw order for.
pub const LEAF_ORDERS: usize = 8;

/// Leaf cards are drawn nearest the camera first. They are alpha-tested, so the GPU tests
/// their depth only after their fragment shader has run (it may discard), and what
/// spares it the cards behind is its coarse per-tile test against the depth already
/// written: the nearer cards must be drawn first. A dense shrub filling a quarter of the
/// view ran 160 million prepass fragments a frame in the cards' authored order, 86 million
/// outermost first (docs/design/frame-rate-audit.md §10). Each leaf mesh comes in
/// [`LEAF_ORDERS`] orders, the cards sorted from the side the camera is on for each
/// heading around the trunk, and [`order_leaves`] picks the one for the camera's heading.
#[derive(Component)]
pub struct LeafOrder {
    pub meshes: Arc<[Handle<Mesh>; LEAF_ORDERS]>,
    pub current: usize,
}

/// Discrete branch-volume LOD (`9012` MaxVol <-> `9008` MinVol) with hysteresis.
#[derive(Component)]
pub struct BarkLod {
    pub lod0: Handle<Mesh>,
    pub lod1: Handle<Mesh>,
    pub dist_sq: f32,
    pub coarse: bool,
}

impl BarkLod {
    pub fn new(lod0: Handle<Mesh>, lod1: Handle<Mesh>, dist: f32) -> Self {
        Self { lod0, lod1, dist_sq: dist * dist, coarse: false }
    }
}

/// Switches bark meshes between LOD 0 (`9012`) and LOD 1 (`9008`) by camera distance.
pub fn update_bark_lod(
    camera: Query<&GlobalTransform, With<nvf_play::PlayerCamera>>,
    mut bark: Query<(&GlobalTransform, &mut BarkLod, &mut Mesh3d)>,
) {
    let Ok(eye) = camera.single().map(|c| c.translation()) else { return };
    for (local, mut lod, mut mesh) in &mut bark {
        let d2 = local.translation().distance_squared(eye);
        let want_coarse = if lod.coarse {
            d2 >= lod.dist_sq * 0.85
        } else {
            d2 > lod.dist_sq * 1.15
        };
        if want_coarse != lod.coarse {
            lod.coarse = want_coarse;
            mesh.0 = if want_coarse { lod.lod1.clone() } else { lod.lod0.clone() };
        }
    }
}

/// The heading (of [`LEAF_ORDERS`]) the camera at `eye` lies in from a tree whose own
/// space `local` is (game space, z up): the nearest one.
pub fn leaf_heading(local: &GlobalTransform, eye: Vec3) -> usize {
    let p = local.affine().inverse().transform_point3(eye);
    let a = p.y.atan2(p.x);
    let step = std::f32::consts::TAU / LEAF_ORDERS as f32;
    ((a / step).round() as i64).rem_euclid(LEAF_ORDERS as i64) as usize
}

/// Each leaf mesh drawn in the order for the camera's heading.
pub fn order_leaves(
    camera: Query<&GlobalTransform, With<nvf_play::PlayerCamera>>,
    mut leaves: Query<(&GlobalTransform, &mut LeafOrder, &mut Mesh3d)>,
) {
    let Ok(eye) = camera.single().map(|c| c.translation()) else { return };
    if !leaf_orders_on() {
        return;
    }
    for (local, mut order, mut mesh) in &mut leaves {
        let k = leaf_heading(local, eye);
        if k != order.current {
            order.current = k;
            mesh.0 = order.meshes[k].clone();
        }
    }
}

/// Whether leaf cards change their draw order with the camera (test aid
/// `NVF_PLAY_TEST_LEAF_ORDER=authored` keeps the first: heading 0's).
fn leaf_orders_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("NVF_PLAY_TEST_LEAF_ORDER").map_or(true, |v| v != "authored"))
}

/// The index list of leaf cards (each `(first vertex, place)`, four vertices from the
/// first) sorted for heading `k`: the cards furthest towards that heading from the
/// cards' centre first.
fn leaf_indices(cards: &[(u32, Vec3)], k: usize) -> Vec<u32> {
    let n = cards.len().max(1) as f32;
    let centre = cards.iter().fold(Vec3::ZERO, |a, c| a + c.1) / n;
    let a = std::f32::consts::TAU * k as f32 / LEAF_ORDERS as f32;
    let dir = Vec3::new(a.cos(), a.sin(), 0.0);
    let mut sorted: Vec<&(u32, Vec3)> = cards.iter().collect();
    sorted.sort_by(|x, y| (y.1 - centre).dot(dir).total_cmp(&(x.1 - centre).dot(dir)));
    sorted.iter().flat_map(|&&(f, _)| [f, f + 1, f + 2, f, f + 2, f + 3]).collect()
}

/// One TREE base made drawable: parts in tree space (size 1) and the scale to game units.
pub struct TreeVisual {
    pub parts: Vec<TreePart>,
    pub scale: f32,
}

/// Generated trees per TREE FormID; `None` remembers a failure (the caller falls back
/// to the billboard).
#[derive(Resource, Default)]
pub struct TreeCache(HashMap<u32, Option<Arc<TreeVisual>>>);

impl TreeCache {
    /// Trees generated (the stress census).
    pub fn len(&self) -> usize {
        self.0.values().flatten().count()
    }
}

#[derive(SystemParam)]
pub struct TreeCtx<'w> {
    cache: ResMut<'w, TreeCache>,
    leaf_materials: ResMut<'w, Assets<LeafMaterial>>,
    bark_materials: ResMut<'w, Assets<BarkMaterial>>,
}

impl TreeCtx<'_> {
    /// Whether TREE `tree`'s geometry was built (or found missing) already, so
    /// [`Self::visual`] reads nothing.
    pub fn built(&self, tree: u32) -> bool {
        self.cache.0.contains_key(&tree)
    }

    pub fn visual(&mut self, world: &WorldData, tree: u32, models: &mut ModelCtx) -> Option<Arc<TreeVisual>> {
        if let Some(v) = self.cache.0.get(&tree) {
            return v.clone();
        }
        let made = build(world, tree, models, &mut self.leaf_materials, &mut self.bark_materials).map(Arc::new);
        if made.is_none() {
            warn!("TREE {tree:08X}: no generated geometry, drawing its billboard");
        }
        self.cache.0.insert(tree, made.clone());
        made
    }
}

/// CPU tree geometry prepared from a winning `TREE` record and its `.spt` recipe.
pub(crate) struct TreeGeometry {
    pub record: fnv_world::placed::TreeRecord,
    pub recipe: fnv_spt::Tree,
    pub wood: fnv_spt::Geometry,
    pub strips: fnv_spt::Geometry,
    pub scale: f32,
}

// [design] Stable across cache rebuilds within a launch; uses the winning record's SNAM
// seed list when present, falling back to the embedded `.spt` seed.
fn variant_seed(embedded: u32, seeds: &[u32]) -> u32 {
    use std::hash::{BuildHasher, RandomState};
    use std::sync::LazyLock;
    static SESSION: LazyLock<RandomState> = LazyLock::new(RandomState::new);
    match seeds {
        [] => embedded,
        [seed] => *seed,
        list => list[(SESSION.hash_one((embedded, list)) % list.len() as u64) as usize],
    }
}

// Deterministic per-card hash indexed BEFORE alpha trimming so an empty atlas cell never
// shifts mirroring, rotation, or color-variance draws on subsequent cards.
fn card_hash(seed: u32, index: usize, salt: u64) -> u64 {
    use std::hash::BuildHasher;
    std::hash::BuildHasherDefault::<std::hash::DefaultHasher>::default().hash_one((seed, index as u64, salt))
}

/// Horizontal mirroring flag (~50% true) matching SpeedTree 4.x's mirrored card slots.
fn card_mirrored(seed: u32, index: usize) -> bool {
    (card_hash(seed, index, 0xA5A5_5A5A) & 1) != 0
}

/// Deterministic per-card rotation `(sin, cos)` drawn uniformly from `min..=max` degrees.
fn card_rotation(seed: u32, index: usize, min: f32, max: f32) -> (f32, f32) {
    let hash = card_hash(seed, index, 0);
    let u = (hash >> 40) as f32 / 16_777_216.0;
    (min + (max - min) * u).to_radians().sin_cos()
}

/// Two deterministic `[-1, 1]` draws for `.spt` tag `4002` per-card color variance.
fn card_color_jitter(seed: u32, index: usize) -> (f32, f32) {
    let h = card_hash(seed, index, 0x9E37_79B9);
    let a = ((h >> 40) as f32 / 16_777_216.0) * 2.0 - 1.0;
    let b = (((h >> 16) & 0xFF_FFFF) as f32 / 16_777_216.0) * 2.0 - 1.0;
    (a, b)
}

/// [observed] SpeedTree 4.x nominal size (`tag 2006`) multiplied by 10 game units per
/// SpeedTree unit matches original FNV 1.4.0.525 tree heights across all 10 `.spt` files.
fn recipe_scale(entries: &[fnv_spt::Entry]) -> Option<f32> {
    let base = entries.iter().rev().find(|e| e.tag == 2006)?.payload.f32()?;
    let scale = 10.0 * base;
    (scale.is_finite() && scale > 0.0).then_some(scale)
}

/// Preserve authored SpeedTree `4005 * 10 * Size` card dimensions and aspect ratio,
/// applying only a generous safety cap (`[design]`) for malformed recipes.
fn leaf_card_size(tree_size: f32, raw_size: [f32; 2], tree_scale: f32) -> [f32; 2] {
    if !tree_scale.is_finite() || tree_scale <= 0.0 || !tree_size.is_finite() || tree_size <= 0.0 {
        return [0.0; 2];
    }
    const MAX_WORLD_CARD: f32 = 2000.0;
    fnv_spt::fit_card(raw_size, MAX_WORLD_CARD / tree_scale)
}

/// [design] PBR crown leaf brightness factor (`[0.24, 1.0]`): combines vertical crown
/// shading with radial core-to-rim interior occlusion so shaded foliage crevices keep
/// depth while preserving sunlit outer tips.
fn crown_leaf_brightness(dimming: f32, dimming_on: bool, height_frac: f32, radial_norm: f32) -> f32 {
    let d = if dimming.is_finite() { dimming.clamp(0.0, 1.0) } else { 0.0 };
    if d <= 0.0 {
        return 1.0;
    }
    let d_eff = d.max(0.45);
    let h = height_frac.clamp(0.0, 1.0);
    let r = radial_norm.clamp(0.0, 1.0);
    let vert = (1.0 - 0.62 * d_eff) + 0.62 * d_eff * h.powf(0.45);
    let rad_strength = if dimming_on { 0.58 } else { 0.42 };
    let radial = (1.0 - rad_strength * d_eff) + rad_strength * d_eff * r.powf(0.80);
    (vert * radial).clamp(0.24, 1.0)
}

/// Softens SpeedTree frond brightness so shaded frond undersides stay readable.
fn frond_leaf_brightness(raw_dim: f32, height_frac: f32) -> f32 {
    let base = raw_dim.clamp(0.22, 1.0);
    let h = height_frac.clamp(0.0, 1.0);
    (base * (0.88 + 0.12 * h)).clamp(0.22, 1.0)
}

/// Softens branch dimming because trunks also receive real-time canopy shadow maps.
fn bark_brightness(raw: f32) -> f32 {
    0.40 + 0.60 * raw
}

/// Returns `true` iff every emitted vertex attribute, crown bound, and leaf field is finite.
fn geometry_is_finite(g: &fnv_spt::Geometry) -> bool {
    g.positions.iter().flatten().all(|v| v.is_finite())
        && g.normals.iter().flatten().all(|v| v.is_finite())
        && g.uvs.iter().flatten().all(|v| v.is_finite())
        && g.wind_weights.iter().all(|v| v.is_finite())
        && g.crown.iter().all(|v| v.is_finite())
        && g.leaves.iter().all(|l| {
            l.position.iter().all(|v| v.is_finite())
                && l.normal.iter().all(|v| v.is_finite())
                && l.size.iter().all(|v| v.is_finite())
                && l.pivot.iter().all(|v| v.is_finite())
                && l.wind_weight.is_finite()
        })
}

impl TreeGeometry {
    pub fn from_record_and_bytes(rec: fnv_world::placed::TreeRecord, bytes: &[u8]) -> Option<Self> {
        let (spt, g, fronds, native_scale) = match nvf_assets::guard::guarded(|| {
            let entries = fnv_spt::parse_entries(bytes).map_err(|e| e.to_string())?;
            let mut spt = fnv_spt::Tree::from_entries(&entries).map_err(|e| e.to_string())?;
            spt.seed = variant_seed(spt.seed, &rec.seeds);
            spt.align_leaf_rows();
            let native_scale = recipe_scale(&entries);
            drop(entries);
            let (g, fronds) = fnv_spt::generate_speedtree4_with_fronds(&spt);
            if !geometry_is_finite(&g) || !geometry_is_finite(&fronds) {
                return Err("non-finite generated tree geometry".into());
            }
            Ok((spt, g, fronds, native_scale))
        }) {
            Ok(v) => v,
            Err(e) => {
                warn!("{}: {e}", rec.model);
                return None;
            }
        };
        let scale = match native_scale {
            Some(scale) => scale,
            None => rec.size? / g.width().max(g.top()).max(1e-6),
        };
        if !scale.is_finite() || scale <= 0.0 {
            return None;
        }
        Some(Self { record: rec, recipe: spt, wood: g, strips: fronds, scale })
    }

    /// CNAM `branch_dimming` increases attenuation (`floor = 1.0 - dimming`), matching
    /// original FNV 1.4.0.525 bright bark on `0.2`-dimming oak/maple/elm trunks.
    pub fn branch_brightness(&self, dimming: f32, z: f32) -> f32 {
        if !dimming.is_finite() {
            return 1.0;
        }
        self.wood.brightness(1.0 - dimming, z)
    }

    /// Trunk wind flexibility (`6002` at base). Preserves explicit `0.0` so rigid trunks
    /// keep stationary bark, fronds, leaf anchors, and crown shadow.
    pub fn trunk_flexibility(&self) -> f32 {
        self.recipe
            .levels
            .first()
            .map(|l| l.curves[2].at(0.0))
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(0.25)
            .clamp(0.0, 1.5)
    }

    /// Conservative mesh-space AABB sway padding covering peak SpeedTree rock displacement.
    pub fn sway_pad(&self) -> f32 {
        let top = self.wood.top();
        let base = 0.3 * top;
        let peak_w = self
            .wood
            .wind_weights
            .iter()
            .copied()
            .chain(self.wood.leaves.iter().map(|l| l.wind_weight))
            .filter(|w| w.is_finite())
            .fold(0.0f32, |a, w| a.max(w.clamp(0.0, fnv_spt::speedtree4::WIND_WEIGHT_MAX)));
        base.max(peak_w * 0.25 * top)
    }

    /// Conservative crown shadow sphere `(centre.xyz, radius)` in mesh units holding every
    /// leaf card across its reach plus peak differential trunk-sway displacement.
    pub fn crown_sphere(&self, places: impl Iterator<Item = Vec3> + Clone, reach: f32) -> Vec4 {
        let base = crown_sphere(places, reach);
        if base == Vec4::ZERO {
            return Vec4::ZERO;
        }
        let height = self.wood.top().max(1e-4);
        let flex = self.trunk_flexibility().max(0.0);
        let h_c = (base.z / height).clamp(0.0, 1.5);
        let crown_w = ((flex / fnv_spt::speedtree4::WIND_FLEX_REF) * h_c * h_c)
            .clamp(0.0, fnv_spt::speedtree4::WIND_WEIGHT_MAX);
        let max_dw = self
            .wood
            .leaves
            .iter()
            .map(|l| (l.wind_weight.clamp(0.0, fnv_spt::speedtree4::WIND_WEIGHT_MAX) - crown_w).abs())
            .fold(0.0f32, f32::max);
        let wind_diff = max_dw * 0.25 * height;
        Vec4::new(base.x, base.y, base.z, base.w + wind_diff)
    }

    /// Builds a Bevy `Mesh` for one bark LOD level (`wood`), embedding per-vertex wind
    /// flexibility weights in `UV_1` and softened branch dimming when configured.
    pub fn bark_mesh(&self, wood: &fnv_spt::Geometry) -> Mesh {
        let mut mesh = Mesh::new(
            bevy::mesh::PrimitiveTopology::TriangleList,
            bevy::asset::RenderAssetUsages::RENDER_WORLD,
        );
        if let Some(d) = self.record.branch_dimming {
            let c: Vec<[f32; 4]> = wood
                .positions
                .iter()
                .map(|p| dim_colour(bark_brightness(self.branch_brightness(d, p[2]))))
                .collect();
            mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, c);
        }
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, wood.positions.clone());
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, wood.normals.clone());
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, wood.uvs.clone());
        if wood.wind_weights.len() == wood.positions.len() {
            let w: Vec<[f32; 2]> = wood.wind_weights.iter().map(|&v| [v, 1.0]).collect();
            mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, w);
        }
        mesh.insert_indices(bevy::mesh::Indices::U32(wood.indices.clone()));
        mesh
    }

    /// Optional discrete LOD 1 bark geometry (`9008` MinVol vs `9012` MaxVol) and
    /// world-unit camera switch distance derived from tags `2003`/`2001`.
    pub fn bark_lod1(&self) -> Option<(fnv_spt::Geometry, f32)> {
        if self.wood.indices.is_empty() {
            return None;
        }
        let max_v = if self.recipe.lod_max_volume.is_finite() {
            self.recipe.lod_max_volume.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let min_v = self.recipe.lod_min_volume?.clamp(0.0, 1.0);
        let lod1_vol = min_v.min(max_v);
        if max_v <= 0.05 || lod1_vol >= max_v - 0.05 {
            return None;
        }
        let coarse = fnv_spt::speedtree4::generate_lod(&self.recipe, lod1_vol, None);
        if coarse.indices.is_empty() || coarse.indices.len() * 10 > self.wood.indices.len() * 9 {
            return None;
        }
        let near = if self.recipe.lod_near_dist.is_finite() {
            self.recipe.lod_near_dist.max(0.0)
        } else {
            100.0
        };
        let far = if self.recipe.lod_far_dist.is_finite() {
            self.recipe.lod_far_dist.max(near + 10.0)
        } else {
            1100.0
        };
        let switch_dist = ((near + 0.50 * (far - near)) * 10.0).clamp(2800.0, 9000.0);
        Some((coarse, switch_dist))
    }

    /// Smooth leaf LOD transition distances `(near, far)` in world units derived from
    /// tags `2003`/`2001`.
    pub fn leaf_lod_range(&self) -> Vec2 {
        let near = if self.recipe.lod_near_dist.is_finite() {
            (self.recipe.lod_near_dist * 10.0).clamp(2400.0, 6000.0)
        } else {
            2800.0
        };
        let far = if self.recipe.lod_far_dist.is_finite() {
            (self.recipe.lod_far_dist * 10.0).clamp(near + 1200.0, 14000.0)
        } else {
            (near + 4000.0).min(14000.0)
        };
        Vec2::new(near, far)
    }

    /// CNAM shader inputs: curvature gain (`x`) and canopy shadow radius (`y`) in mesh units.
    pub fn leaf_shape(&self) -> Vec2 {
        let curvature = self.record.leaf_curvature.filter(|v| v.is_finite() && *v >= 0.0);
        let radius = self.record.shadow_radius.filter(|v| *v >= 0).map(|r| r as f32 / self.scale);
        Vec2::new(curvature.unwrap_or(-1.0), radius.filter(|r| r.is_finite()).unwrap_or(-1.0))
    }

    /// Builds a Bevy `Mesh` for segmented SpeedTree frond strips (`10003` UVs) when enabled.
    pub fn frond_mesh(&self) -> Option<Mesh> {
        if !self.recipe.fronds.enabled
            || !self.recipe.fronds.has_valid_uvs()
            || self.strips.indices.is_empty()
            || self.strips.positions.is_empty()
        {
            return None;
        }
        let mut mesh = Mesh::new(
            bevy::mesh::PrimitiveTopology::TriangleList,
            bevy::asset::RenderAssetUsages::RENDER_WORLD,
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.strips.positions.clone());
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.strips.normals.clone());
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.strips.uvs.clone());
        if self.strips.wind_weights.len() == self.strips.positions.len() {
            let w: Vec<[f32; 2]> = self.strips.wind_weights.iter().map(|&v| [v, 1.0]).collect();
            mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, w);
        }
        if let Some(d) = self.record.leaf_dimming {
            let top = self.wood.top().max(1.0);
            let colours: Vec<[f32; 4]> = self
                .strips
                .positions
                .iter()
                .map(|p| {
                    let b = frond_leaf_brightness(self.wood.brightness(d, p[2]), (p[2] / top).clamp(0.0, 1.0));
                    dim_colour(b)
                })
                .collect();
            mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colours);
        }
        mesh.insert_indices(bevy::mesh::Indices::U32(self.strips.indices.clone()));
        Some(mesh)
    }
}

fn build(
    world: &WorldData,
    tree: u32,
    models: &mut ModelCtx,
    leaf_materials: &mut Assets<LeafMaterial>,
    bark_materials: &mut Assets<BarkMaterial>,
) -> Option<TreeVisual> {
    let rec = fnv_world::placed::tree_record(world.lo, world.schema, tree)?;
    let bytes = models.data.read(&rec.model)?;
    let geometry = TreeGeometry::from_record_and_bytes(rec, &bytes)?;
    let (rec, spt, g, scale) = (&geometry.record, &geometry.recipe, &geometry.wood, geometry.scale);
    let mut parts = Vec::new();
    let (rock, rustle) = angular_speeds(rec.rock_speed.unwrap_or(1.0), rec.rustle_speed.unwrap_or(1.0));
    let flex = geometry.trunk_flexibility();
    let wind = WindParams { wind: Vec4::ZERO, motion: Vec4::new(flex, rock, rustle, g.top()), ..default() };
    let sway = geometry.sway_pad();

    if !g.indices.is_empty() {
        let bark = bark_texture(&spt.bark_texture);
        let image = bark.and_then(|b| models.textures.get(&b, true, &models.data, &mut models.images, models.formats.as_deref()));
        let aabb = bounds(g.positions.iter().copied(), sway);
        let mesh = geometry.bark_mesh(g);
        let bark_lod1 = geometry
            .bark_lod1()
            .map(|(coarse, dist)| (models.meshes.add(geometry.bark_mesh(&coarse)), dist));
        let mat = bark_materials.add(BarkMaterial {
            base: StandardMaterial {
                base_color: if image.is_some() { Color::WHITE } else { Color::srgb(0.3, 0.25, 0.2) },
                base_color_texture: image,
                perceptual_roughness: 0.9,
                reflectance: 0.2,
                ..default()
            },
            extension: BarkWind { wind },
        });
        parts.push(TreePart { mesh: models.meshes.add(mesh), material: PartMaterial::Bark(mat), aabb, leaf_orders: None, bark_lod1 });
    }

    let has_cards = !g.leaves.is_empty();
    let frond_mesh = geometry.frond_mesh();
    if has_cards || frond_mesh.is_some() {
        let texture = rec.leaf_texture.as_deref();
        let image = texture.and_then(|t| models.textures.get(t, true, &models.data, &mut models.images, models.formats.as_deref()));
        let Some(image) = image else {
            if has_cards {
                return None;
            }
            return (!parts.is_empty()).then_some(TreeVisual { parts, scale });
        };

        if let Some(fmesh) = frond_mesh {
            let fbounds = bounds(geometry.strips.positions.iter().copied(), sway);
            let mat = bark_materials.add(BarkMaterial {
                base: StandardMaterial {
                    base_color: Color::WHITE,
                    base_color_texture: Some(image.clone()),
                    alpha_mode: AlphaMode::Mask(FROND_ALPHA_CUTOFF),
                    cull_mode: None,
                    double_sided: true,
                    perceptual_roughness: 1.0,
                    reflectance: 0.1,
                    ..default()
                },
                extension: BarkWind { wind },
            });
            parts.push(TreePart { mesh: models.meshes.add(fmesh), material: PartMaterial::Bark(mat), aabb: fbounds, leaf_orders: None, bark_lod1: None });
        }

        if has_cards {
            let texture = texture?;
            let alpha = trim_leaves().then(|| {
                let path = nvf_assets::texture::resolved_path(texture, |p| models.data.vfs.exists(p));
                models.data.read(&path).and_then(|b| nvf_assets::texture::alpha_map(&b))
            }).flatten();
            let mut kept_parts: HashMap<usize, Option<[f32; 4]>> = HashMap::new();
            let (mut whole_area, mut kept_area) = (0.0f32, 0.0f32);
            let n = g.leaves.len();
            let (mut pos, mut nor, mut uv, mut corner) = (
                Vec::with_capacity(4 * n),
                Vec::with_capacity(4 * n),
                Vec::with_capacity(4 * n),
                Vec::with_capacity(4 * n),
            );
            let mut colour = Vec::with_capacity(4 * n);
            let mut reach = 0.0f32;
            let (mut c_min, mut c_max) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
            for l in &g.leaves {
                let p = Vec3::from_array(l.position);
                c_min = c_min.min(p);
                c_max = c_max.max(p);
            }
            let crown_core = Vec3::new(
                (c_min.x + c_max.x) * 0.5,
                (c_min.y + c_max.y) * 0.5,
                c_min.z + 0.35 * (c_max.z - c_min.z),
            );
            let crown_max_dist = g
                .leaves
                .iter()
                .map(|l| Vec3::from_array(l.position).distance(crown_core))
                .fold(0.0f32, f32::max)
                .max(1e-4);

            let mut cards: Vec<(u32, Vec3)> = Vec::with_capacity(n);
            let tree_size = scale * g.width().max(g.top());
            let angles = rec
                .min_leaf_angle
                .zip(rec.max_leaf_angle)
                .filter(|&(lo, hi)| lo.is_finite() && hi.is_finite() && lo >= 0.0 && hi >= lo);
            for (index, l) in g.leaves.iter().enumerate() {
                let [w, h] = leaf_card_size(tree_size, l.size, scale);
                let [px, py] = l.pivot;
                let (x0, x1, y0, y1) = (-px * w, (1.0 - px) * w, -py * h, (1.0 - py) * h);
                if ![w, h, x0, x1, y0, y1].iter().all(|v| v.is_finite()) {
                    continue;
                }
                let mirrored = card_mirrored(spt.seed, index);
                let rotation = angles.map(|(lo, hi)| card_rotation(spt.seed, index, lo, hi));
                let dx = x0.abs().max(x1.abs());
                let dy = y0.abs().max(y1.abs());
                // Worst-case rotated reach plus max 1.16× LOD scale + 0.08 wind flutter.
                let card_reach = dx.hypot(dy) * 1.25;
                reach = reach.max(card_reach);
                let c = spt
                    .leaf_uvs
                    .get(l.map)
                    .copied()
                    .filter(fnv_spt::atlas_uv_quad_valid)
                    .unwrap_or([1.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0]);
                let at = |k: usize| [c[2 * k], c[2 * k + 1]];
                let (bl, br, tl) = (at(1), at(0), at(2));
                let u_span = bl[0].max(br[0]).max(tl[0]) - bl[0].min(br[0]).min(tl[0]);
                let v_span = bl[1].max(br[1]).max(tl[1]) - bl[1].min(br[1]).min(tl[1]);
                let trim_allowed = u_span <= 1.05 && v_span <= 1.05 && bl[0].abs() <= 1024.0 && bl[1].abs() <= 1024.0;
                let [s0, s1, t0, t1] = match &alpha {
                    Some(a) if trim_allowed => match *kept_parts
                        .entry(l.map)
                        .or_insert_with(|| a.kept_part(bl, br, tl, LEAF_CLEAR, LEAF_PAD))
                    {
                        Some(k) => k,
                        None => continue,
                    },
                    _ => [0.0, 1.0, 0.0, 1.0],
                };
                whole_area += w * h;
                kept_area += w * h * (s1 - s0) * (t1 - t0);
                let uv_at = |s: f32, t: f32| {
                    [
                        bl[0] + s * (br[0] - bl[0]) + t * (tl[0] - bl[0]),
                        bl[1] + s * (br[1] - bl[1]) + t * (tl[1] - bl[1]),
                    ]
                };
                let (x0, x1, y0, y1) = (
                    x0 + s0 * (x1 - x0),
                    x0 + s1 * (x1 - x0),
                    y0 + t0 * (y1 - y0),
                    y0 + t1 * (y1 - y0),
                );
                let d = rec
                    .leaf_dimming
                    .or_else(|| spt.leaf_dimming_on.then_some(spt.leaf_dimming_pct))
                    .unwrap_or(0.0);
                let [lo, hi] = g.crown;
                let height_frac = if hi > lo { ((l.position[2] - lo) / (hi - lo)).clamp(0.0, 1.0) } else { 1.0 };
                let r_norm = (Vec3::from_array(l.position).distance(crown_core) / crown_max_dist).clamp(0.0, 1.0);
                let light = crown_leaf_brightness(d, spt.leaf_dimming_on, height_frac, r_norm);
                let (base_rgb, col_var) = spt
                    .leaf_maps
                    .get(l.map)
                    .map(|m| {
                        let rgb = m.color.map(|c| if c.is_finite() { c.clamp(0.2, 1.0) } else { 1.0 });
                        let v = if m.color_variance.is_finite() { m.color_variance.clamp(0.0, 0.5) } else { 0.0 };
                        (rgb, v)
                    })
                    .unwrap_or(([1.0; 3], 0.0));
                let (jv, jh) = card_color_jitter(spt.seed, index);
                let v_mul = (1.0 + jv * col_var * 0.85).clamp(0.62, 1.22);
                let warm = jh * col_var * 0.18;
                // Alpha packs the inherited trunk wind flexibility weight (unpacked in
                // tree.wesl vertex pass and restored to 1.0 before fragment shading).
                let wind_a = if l.wind_weight.is_finite() { l.wind_weight.max(0.0) } else { 0.0 };
                let tint = [
                    (base_rgb[0] * light * v_mul * (1.0 + warm)).clamp(0.0, 1.0).powf(1.95),
                    (base_rgb[1] * light * v_mul * (1.0 + 0.35 * warm)).clamp(0.0, 1.0).powf(1.95),
                    (base_rgb[2] * light * v_mul * (1.0 - warm)).clamp(0.0, 1.0).powf(1.95),
                    wind_a,
                ];
                let corners = if mirrored {
                    [(-x1, y0, s1, t0), (-x0, y0, s0, t0), (-x0, y1, s0, t1), (-x1, y1, s1, t1)]
                } else {
                    [(x0, y0, s0, t0), (x1, y0, s1, t0), (x1, y1, s1, t1), (x0, y1, s0, t1)]
                };
                let mut quad_uvs = [[0.0f32; 2]; 4];
                let mut quad_corners = [[0.0f32; 2]; 4];
                let mut valid = true;
                for (i, (cx, cy, s, t)) in corners.into_iter().enumerate() {
                    let q_uv = uv_at(s, t);
                    let q_corner = match rotation {
                        Some((sn, cs)) => [cs * cx - sn * cy, sn * cx + cs * cy],
                        None => [cx, cy],
                    };
                    if !q_uv.iter().chain(q_corner.iter()).all(|v| v.is_finite()) {
                        valid = false;
                        break;
                    }
                    quad_uvs[i] = q_uv;
                    quad_corners[i] = q_corner;
                }
                if !valid {
                    continue;
                }
                let first = pos.len() as u32;
                cards.push((first, Vec3::from_array(l.position)));
                for i in 0..4 {
                    pos.push(l.position);
                    nor.push(l.normal);
                    uv.push(quad_uvs[i]);
                    corner.push(quad_corners[i]);
                    colour.push(tint);
                }
            }
            debug!("{}: leaf cards cut to {:.0} % of their area", rec.model, 100.0 * kept_area / whole_area.max(1e-6));
            LEAF_AREA.lock().unwrap_or_else(|e| e.into_inner()).add(whole_area, kept_area);
            if !cards.is_empty() {
                let aabb = bounds(pos.iter().copied(), reach + sway);
                let crown = geometry.crown_sphere(cards.iter().map(|c| c.1), reach);
                let mut mesh = Mesh::new(bevy::mesh::PrimitiveTopology::TriangleList, bevy::asset::RenderAssetUsages::RENDER_WORLD);
                mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
                mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, nor);
                mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv);
                mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, corner);
                mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colour);
                let orders: [Handle<Mesh>; LEAF_ORDERS] = std::array::from_fn(|k| {
                    let mut m = mesh.clone();
                    m.insert_indices(bevy::mesh::Indices::U32(leaf_indices(&cards, k)));
                    models.meshes.add(m)
                });
                let mat = leaf_materials.add(LeafMaterial {
                    base: StandardMaterial {
                        base_color_texture: Some(image),
                        alpha_mode: AlphaMode::Mask(LEAF_ALPHA_CUTOFF),
                        cull_mode: None,
                        double_sided: true,
                        perceptual_roughness: 1.0,
                        reflectance: 0.1,
                        ..default()
                    },
                    extension: LeafCards {
                        wind: WindParams {
                            crown,
                            leaf_shape: geometry.leaf_shape(),
                            lod_fade: geometry.leaf_lod_range(),
                            ..wind
                        },
                    },
                });
                parts.push(TreePart {
                    mesh: orders[0].clone(),
                    material: PartMaterial::Leaves(mat),
                    aabb,
                    leaf_orders: Some(Arc::new(orders)),
                    bark_lod1: None,
                });
            }
        }
    }
    (!parts.is_empty()).then_some(TreeVisual { parts, scale })
}

/// The sphere (centre, radius; the mesh's own units) holding every leaf card as the shadow
/// pass draws it: about the centre of the cards' places, out to the farthest place plus
/// a card's reach. A tree without cards gets radius 0 (no crown shadow).
fn crown_sphere(places: impl Iterator<Item = Vec3> + Clone, reach: f32) -> Vec4 {
    let (lo, hi) = places.clone().fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(lo, hi), p| (lo.min(p), hi.max(p)));
    if lo.x > hi.x {
        return Vec4::ZERO;
    }
    let centre = (lo + hi) * 0.5;
    let far = places.map(|p| p.distance(centre)).fold(0.0f32, f32::max);
    centre.extend(far + reach)
}

/// Leaf cards keep the part of their cell above this alpha (of 255), [`LEAF_PAD`] texels
/// wider: well under the cutoff, so the soft edge a multisampled view draws from the
/// alpha just under the cutoff (nvf_assets coverage.wesl) is kept, and a coarser mip,
/// which spreads the visible texels, loses at most a sliver at the card's edge.
const LEAF_CLEAR: u8 = 8;
const LEAF_PAD: f32 = 2.0;

/// Whether leaf cards are cut to their visible part (test aid
/// `NVF_PLAY_TEST_LEAF_CARDS=whole` keeps them whole).
fn trim_leaves() -> bool {
    std::env::var("NVF_PLAY_TEST_LEAF_CARDS").map_or(true, |v| v != "whole")
}

/// The leaf cards' area before and after cutting, over the trees built so far.
#[derive(Default)]
pub struct LeafArea {
    pub whole: f64,
    pub kept: f64,
    pub trees: u32,
}

impl LeafArea {
    fn add(&mut self, whole: f32, kept: f32) {
        self.whole += f64::from(whole);
        self.kept += f64::from(kept);
        self.trees += 1;
        if self.trees.is_power_of_two() {
            info!("leaf cards: {} tree models' cards cut to {:.0} % of their area", self.trees, 100.0 * self.kept / self.whole.max(1e-6));
        }
    }
}

pub static LEAF_AREA: std::sync::Mutex<LeafArea> = std::sync::Mutex::new(LeafArea { whole: 0.0, kept: 0.0, trees: 0 });

/// Vertex colour for a dimming brightness. The brightness is a display-space factor (the
/// original shades in display space [hypothesis]); this renderer lights in linear space,
/// where the same darkening is the factor to the power 2.2.
fn dim_colour(brightness: f32) -> [f32; 4] {
    let l = brightness.clamp(0.0, 1.0).powf(2.2);
    [l, l, l, 1.0]
}

/// `textures\trees\branches\<file name of the authored bark path, .dds>` (speedtree.md §6).
fn bark_texture(authored: &str) -> Option<String> {
    let name = authored.rsplit(['\\', '/']).next()?.trim();
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    (!stem.is_empty()).then(|| format!("textures\\trees\\branches\\{}.dds", stem.to_ascii_lowercase()))
}

fn bounds(points: impl Iterator<Item = [f32; 3]>, pad: f32) -> Aabb {
    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for p in points {
        lo = lo.min(Vec3::from_array(p));
        hi = hi.max(Vec3::from_array(p));
    }
    if lo.x > hi.x {
        (lo, hi) = (Vec3::ZERO, Vec3::ZERO);
    }
    Aabb::from_min_max(lo - pad, hi + pad)
}

/// Spawn a tree's parts under `parent` with the reference transform `rt` (game space,
/// relative to the parent). Returns the number of parts.
pub fn spawn(commands: &mut Commands, parent: Entity, v: &TreeVisual, rt: Mat4, extra: impl Bundle + Clone) -> usize {
    let t = Transform::from_matrix(rt * Mat4::from_scale(Vec3::splat(v.scale)));
    for p in &v.parts {
        let common = (Mesh3d(p.mesh.clone()), t, p.aabb, NoAutoAabb, extra.clone(), crate::shadow_rate::TreePart);
        match &p.material {
            PartMaterial::Bark(m) => {
                if let Some((lod1, dist)) = &p.bark_lod1 {
                    let lod = BarkLod::new(p.mesh.clone(), lod1.clone(), *dist);
                    commands.entity(parent).with_child((common, MeshMaterial3d(m.clone()), lod));
                } else {
                    commands.entity(parent).with_child((common, MeshMaterial3d(m.clone())));
                }
            }
            // Leaf cards cast shadows (onto the ground and other objects) but receive
            // none: in the shadow pass they face the light, in the main pass the camera,
            // so a tree's own cards blacken its lower half in hard, mismatched blocks
            // [observed]. The crown darkens by the CNAM dimming instead (vertex colours),
            // and the sun's shadow from other objects is taken outside the crown
            // (`NVF_CROWN_SHADOW`, tree.wesl).
            PartMaterial::Leaves(m) => {
                let mut leaves = commands.entity(parent);
                match &p.leaf_orders {
                    Some(orders) => leaves.with_child((
                        common,
                        MeshMaterial3d(m.clone()),
                        bevy::light::NotShadowReceiver,
                        LeafOrder { meshes: orders.clone(), current: 0 },
                    )),
                    None => leaves.with_child((common, MeshMaterial3d(m.clone()), bevy::light::NotShadowReceiver)),
                };
            }
        }
    }
    v.parts.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_world::placed::TreeRecord;

    fn synthetic_spt(tag_2006: Option<f32>, lod_min: Option<f32>, frond_enabled: bool) -> Vec<u8> {
        fn tag(out: &mut Vec<u8>, t: u32) {
            out.extend(t.to_le_bytes());
        }
        fn put_str(out: &mut Vec<u8>, t: u32, s: &str) {
            out.extend(t.to_le_bytes());
            out.extend((s.len() as u32).to_le_bytes());
            out.extend(s.bytes());
        }
        fn put_u32(out: &mut Vec<u8>, t: u32, v: u32) {
            out.extend(t.to_le_bytes());
            out.extend(v.to_le_bytes());
        }
        fn put_f32(out: &mut Vec<u8>, t: u32, v: f32) {
            out.extend(t.to_le_bytes());
            out.extend(v.to_le_bytes());
        }
        fn put_u8(out: &mut Vec<u8>, t: u32, v: u8) {
            out.extend(t.to_le_bytes());
            out.push(v);
        }
        fn put_floats(out: &mut Vec<u8>, t: u32, vals: &[f32]) {
            out.extend(t.to_le_bytes());
            for v in vals {
                out.extend(v.to_le_bytes());
            }
        }
        let mut out = Vec::new();
        put_str(&mut out, 1000, "__IdvSpt_02_");
        tag(&mut out, 1002);
        put_str(&mut out, 2000, "C:\\Synthetic\\\\TestBark.tga");
        put_f32(&mut out, 2001, 1100.0);
        put_u8(&mut out, 2002, 0);
        put_f32(&mut out, 2003, 100.0);
        put_u32(&mut out, 2005, 4242);
        if let Some(sz) = tag_2006 {
            put_f32(&mut out, 2006, sz);
        }
        put_u32(&mut out, 1014, 3);
        let levels = [
            ([0.5, 0.5], 0.04, [-90.0, -90.0], 20.0),
            ([0.2, 0.25], 0.012, [25.0, 55.0], 35.0),
            ([0.0, 0.0], 0.001, [90.0, 90.0], 0.0),
        ];
        for (len, rad, ang, freq) in levels {
            tag(&mut out, 1016);
            for t in 6000..=6007 {
                let (lo, hi) = match t {
                    6002 => (0.25, 0.25),
                    6004 => (len[0], len[1]),
                    6005 => (rad, rad),
                    6007 => (ang[0], ang[1]),
                    _ => (0.0, 1.0),
                };
                let pts = if t == 6006 {
                    "0 1 0.707 -0.707 0.1\n\t1 0 0.707 -0.707 0.1"
                } else {
                    "0 0 0.707 0.707 0.1\n\t1 1 0.707 0.707 0.1"
                };
                put_str(&mut out, t, &format!("BezierSpline {lo}\t{hi}\t0\n{{\n\n\t2\n\t{pts}\n\n}}\n"));
            }
            put_u32(&mut out, 6008, 6);
            put_u32(&mut out, 6009, 6);
            put_f32(&mut out, 6010, 0.2);
            put_f32(&mut out, 6011, 0.95);
            put_f32(&mut out, 6012, freq);
            put_f32(&mut out, 6013, 2.0);
            put_f32(&mut out, 6014, 4.0);
            put_u8(&mut out, 6015, 1);
            put_u8(&mut out, 6016, 1);
            put_str(&mut out, 6017, "BezierSpline 0\t1\t0\n{\n\n\t2\n\t0 0 1 0 0.1\n\t1 1 1 0 0.1\n\n}\n");
            tag(&mut out, 1017);
        }
        tag(&mut out, 1015);
        put_u32(&mut out, 1006, 1);
        tag(&mut out, 1007);
        put_u8(&mut out, 4000, 0);
        put_floats(&mut out, 4001, &[1.0, 1.0, 1.0]);
        put_f32(&mut out, 4002, 0.15);
        put_str(&mut out, 4003, "C:\\Synthetic\\\\Leaf.dds");
        put_floats(&mut out, 4004, &[0.5, 0.25, 0.0]);
        put_floats(&mut out, 4005, &[0.08, 0.08, 0.0]);
        put_floats(&mut out, 4006, &[5.0, 5.0, 0.0]);
        put_f32(&mut out, 4007, 1.0);
        tag(&mut out, 1008);
        tag(&mut out, 9000);
        if let Some(m) = lod_min {
            put_f32(&mut out, 9008, m);
        }
        put_f32(&mut out, 9012, 1.0);
        tag(&mut out, 9001);
        tag(&mut out, 10000);
        tag(&mut out, 10002);
        out.extend(1u32.to_le_bytes());
        for v in [1.0f32, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0] {
            out.extend(v.to_le_bytes());
        }
        if frond_enabled {
            tag(&mut out, 10003);
            out.extend(1u32.to_le_bytes());
            for v in [0.5f32, 0.5, 0.0, 0.5, 0.0, 0.0, 0.5, 0.0] {
                out.extend(v.to_le_bytes());
            }
            tag(&mut out, 13000);
            put_u32(&mut out, 13002, 1);
            put_u32(&mut out, 13003, 0);
            put_u32(&mut out, 13004, 2);
            put_u32(&mut out, 13006, 4);
            put_u8(&mut out, 13007, 1);
            tag(&mut out, 14000);
            put_str(&mut out, 14002, "SyntheticFrond.dds");
            put_f32(&mut out, 14003, 0.12);
            put_f32(&mut out, 14004, 0.25);
            tag(&mut out, 14001);
            tag(&mut out, 13001);
        }
        tag(&mut out, 10001);
        put_u8(&mut out, 22000, 1);
        out
    }

    fn synthetic_record() -> TreeRecord {
        TreeRecord {
            model: "trees\\synthetic_tree.spt".into(),
            leaf_texture: Some("textures\\trees\\leaves\\synthetic.dds".into()),
            size: Some(400.0),
            seeds: vec![77777],
            leaf_curvature: Some(2.0),
            min_leaf_angle: Some(5.0),
            max_leaf_angle: Some(85.0),
            leaf_dimming: Some(0.3),
            branch_dimming: Some(0.2),
            shadow_radius: Some(128),
            rock_speed: Some(1.0),
            rustle_speed: Some(1.0),
        }
    }

    #[test]
    fn wind_speeds() {
        let (rock, rustle) = super::angular_speeds(0.07, 0.35);
        let period = |w: f32| std::f32::consts::TAU / w;
        assert!((period(rock) - 4.0).abs() < 0.3, "{}", period(rock));
        assert!((period(rustle) - 1.0).abs() < 0.1, "{}", period(rustle));
        assert_eq!(super::angular_speeds(-1.0, -1.0), super::angular_speeds(0.0, 0.0));
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(super::angular_speeds(bad, bad), super::angular_speeds(0.0, 0.0));
        }
        let (hi_rock, hi_rustle) = super::angular_speeds(f32::MAX, f32::MAX);
        assert!(hi_rock.is_finite() && hi_rustle.is_finite(), "{hi_rock}, {hi_rustle}");
    }

    #[test]
    fn wind_accessors_honor_codemod_override_zero_interior_and_fallback() {
        use crate::codemod_weather::CodemodSkyOverride;
        use crate::sky::SkyState;
        use fnv_world::lighting::CellLighting;
        use fnv_world::sky::Weather;

        let mut sky = SkyState::default();
        sky.weather = Weather { wind_speed: 255, ..Default::default() };
        sky.prev = Some(Weather { wind_speed: 0, ..Default::default() });
        sky.fade = 0.2;
        sky.look.prev = Some(Weather { wind_speed: 0, ..Default::default() });
        sky.look.fade = 0.8;

        // Absent override: drawn wind uses sky.look.fade, game wind uses sky.fade.
        let drawn = super::wind_vector(&sky);
        let game = super::game_wind_vector(&sky);
        assert!((drawn.w - 0.8).abs() < 0.01, "drawn={drawn:?}");
        assert!((game.w - 0.2).abs() < 0.01, "game={game:?}");

        // Nonzero Code Mod override: Game (x=60, y=80) -> Bevy (0.6, 0, -0.8), speed 100 -> 0.5.
        sky.codemod_override = Some(Box::new(CodemodSkyOverride {
            wind_vector_game: Some([60.0, 80.0, 0.0]),
            ..Default::default()
        }));
        let expected = Vec4::new(0.6, 0.0, -0.8, 0.5);
        assert!((super::wind_vector(&sky) - expected).length() < 1e-4);
        assert!((super::game_wind_vector(&sky) - expected).length() < 1e-4);

        // Explicit zero wind override: default +X direction with zero strength.
        sky.codemod_override = Some(Box::new(CodemodSkyOverride {
            wind_vector_game: Some([0.0, 0.0, 0.0]),
            ..Default::default()
        }));
        assert_eq!(super::wind_vector(&sky), Vec4::new(1.0, 0.0, 0.0, 0.0));
        assert_eq!(super::game_wind_vector(&sky), Vec4::new(1.0, 0.0, 0.0, 0.0));

        // Interior suppresses nonzero Code Mod wind override on both accessors.
        sky.codemod_override = Some(Box::new(CodemodSkyOverride {
            wind_vector_game: Some([120.0, 160.0, 0.0]),
            ..Default::default()
        }));
        sky.interior = Some(CellLighting::default());
        assert_eq!(super::wind_vector(&sky), Vec4::new(1.0, 0.0, 0.0, 0.0));
        assert_eq!(super::game_wind_vector(&sky), Vec4::new(1.0, 0.0, 0.0, 0.0));
    }

    #[test]
    fn crown_sphere_holds_every_card() {
        let places = [Vec3::new(-2.0, 0.0, 10.0), Vec3::new(2.0, 0.0, 10.0), Vec3::new(0.0, 0.0, 14.0)];
        let s = super::crown_sphere(places.iter().copied(), 1.5);
        assert_eq!(s.truncate(), Vec3::new(0.0, 0.0, 12.0));
        for p in places {
            assert!(p.distance(s.truncate()) + 1.5 <= s.w + 1e-5);
        }
        assert_eq!(super::crown_sphere(std::iter::empty(), 1.0), Vec4::ZERO, "no cards: off");
    }

    #[test]
    fn leaf_cards_are_drawn_from_the_heading_side_first() {
        let cards = [(0u32, Vec3::new(-1.0, 0.0, 0.0)), (4, Vec3::ZERO), (8, Vec3::new(1.0, 0.0, 0.0))];
        assert_eq!(super::leaf_indices(&cards, 0), [8, 9, 10, 8, 10, 11, 4, 5, 6, 4, 6, 7, 0, 1, 2, 0, 2, 3]);
        assert_eq!(&super::leaf_indices(&cards, 4)[..6], [0, 1, 2, 0, 2, 3]);
        let tree = GlobalTransform::from(Transform::from_rotation(Quat::from_rotation_z(std::f32::consts::FRAC_PI_2)));
        assert_eq!(super::leaf_heading(&tree, Vec3::new(0.0, 5.0, 0.0)), 0);
        assert_eq!(super::leaf_heading(&tree, Vec3::new(0.0, -5.0, 0.0)), 4);
        assert_eq!(super::leaf_heading(&GlobalTransform::IDENTITY, Vec3::new(-3.0, 0.1, 0.0)), 4);
        assert_eq!(super::leaf_heading(&GlobalTransform::IDENTITY, Vec3::new(1.0, 1.0, 0.0)), 1);
    }

    #[test]
    fn bark_paths() {
        assert_eq!(
            super::bark_texture("C:\\Author\\Trees\\ExampleShrub\\\\ExampleBark.tga").as_deref(),
            Some("textures\\trees\\branches\\examplebark.dds")
        );
        assert_eq!(super::bark_texture(""), None);
    }

    #[test]
    fn recipe_scale_overrides_bnam_and_falls_back_when_absent() {
        let bytes_with_2006 = synthetic_spt(Some(120.0), None, false);
        let g1 = TreeGeometry::from_record_and_bytes(synthetic_record(), &bytes_with_2006).unwrap();
        assert_eq!(g1.scale, 1200.0);
        assert_eq!(g1.recipe.seed, 77777, "SNAM seed overrides embedded seed");

        let bytes_no_2006 = synthetic_spt(None, None, false);
        let g2 = TreeGeometry::from_record_and_bytes(synthetic_record(), &bytes_no_2006).unwrap();
        let expected_fallback = 400.0 / g2.wood.width().max(g2.wood.top()).max(1e-6);
        assert!((g2.scale - expected_fallback).abs() < 1e-3);

        // Missing both tag 2006 and BNAM/OBND fails closed cleanly.
        let mut no_size = synthetic_record();
        no_size.size = None;
        assert!(TreeGeometry::from_record_and_bytes(no_size, &bytes_no_2006).is_none());
    }

    #[test]
    fn cnam_dimming_curvature_shadow_lod_and_fronds_respond_to_record_overrides() {
        let bytes = synthetic_spt(Some(100.0), Some(0.0), true);
        let mut rec = synthetic_record();
        let g_lo = TreeGeometry::from_record_and_bytes(rec.clone(), &bytes).unwrap();

        // Low branch_dimming (0.2) produces brighter lower bark than high branch_dimming (0.8).
        let b_low_dim = g_lo.branch_brightness(0.2, 0.0);
        let b_high_dim = g_lo.branch_brightness(0.8, 0.0);
        assert!(b_low_dim > b_high_dim + 0.4, "{b_low_dim} vs {b_high_dim}");

        // CNAM leaf_curvature and shadow_radius flow directly into shader uniforms.
        let shape = g_lo.leaf_shape();
        assert_eq!(shape.x, 2.0);
        assert!((shape.y - 128.0 / 1000.0).abs() < 1e-5);

        // Overriding CNAM updates outputs immediately without recompiling.
        rec.leaf_curvature = Some(0.5);
        rec.shadow_radius = Some(64);
        rec.seeds = vec![99999];
        let g_override = TreeGeometry::from_record_and_bytes(rec, &bytes).unwrap();
        assert_eq!(g_override.leaf_shape().x, 0.5);
        assert!((g_override.leaf_shape().y - 64.0 / 1000.0).abs() < 1e-5);
        assert_eq!(g_override.recipe.seed, 99999);
        assert_ne!(g_lo.wood.positions, g_override.wood.positions);

        // Explicit 9008 = 0.0 enables discrete bark LOD 1 pruning.
        let lod1 = g_lo.bark_lod1().expect("explicit 9008=0.0 produces coarse bark LOD");
        assert!(lod1.0.indices.len() < g_lo.wood.indices.len());
        assert!((2800.0..=9000.0).contains(&lod1.1));

        // Fronds enabled (13007 = 1) emit a valid frond strip mesh.
        assert!(g_lo.frond_mesh().is_some());
    }
}
