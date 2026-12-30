//! SpeedTree trees (TREE references): geometry generated from the `.spt` parameters by
//! `fnv_spt` (docs/spec-notes/speedtree.md §5), scaled to the record's billboard size.
//! Branches use [`BarkMaterial`] with the bark texture; leaf cards use [`LeafMaterial`],
//! which turns every card towards the camera. Both move in the wind (tree.wesl).

use bevy::camera::primitives::Aabb;
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{ExtendedMaterial, MaterialExtension, MaterialExtensionKey, MaterialExtensionPipeline};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, RenderPipelineDescriptor, SpecializedMeshPipelineError};
use bevy::shader::ShaderRef;
use std::collections::HashMap;
use std::sync::Arc;

pub type LeafMaterial = ExtendedMaterial<StandardMaterial, LeafCards>;
pub type BarkMaterial = ExtendedMaterial<StandardMaterial, BarkWind>;
/// Distant tree billboards (treelod.rs).
pub type BillboardMaterial = ExtendedMaterial<StandardMaterial, TreeBillboards>;

const SHADER: &str = "embedded://nvforever/tree.wesl";

/// Wind direction in game space (degrees from +x towards +y): where the wind blows to.
/// The records give none [observed: WTHR DATA has a wind speed but no direction], so it
/// is fixed: 120°, north-north-west (330° clockwise from north), where the original's
/// tumbleweeds rolled around Goodsprings [observed: o27_tumble 2026-11-06, 308–357°;
/// docs/spec-notes/wind.md]. Was 30° [chosen] until then.
pub const WIND_DIRECTION_DEG: f32 = 120.0;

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
        Ok(())
    }
}

/// Whether leaf cards take the ambient occlusion in the lighting (ssao_lighting.rs) where
/// bevy_pbr's rule gives it the def (alpha-masked, in the prepass). On by default; the
/// switch to leave them out if their shimmer in shade outweighs the darker crowns in
/// pictures [engineering choice, #2897 stage two plan §4].
const LEAVES_READ_AMBIENT_OCCLUSION: bool = true;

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
        // Trees fade in and out with their cells (fade.rs).
        nvf_assets::fade_prepass(descriptor, key.mesh_key);
        nvf_assets::enable_foliage_canopy(descriptor);
        nvf_assets::soft_edges(descriptor, key.mesh_key);
        if !LEAVES_READ_AMBIENT_OCCLUSION {
            nvf_assets::ambient_occlusion_opt_out(descriptor);
        }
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

/// The CNAM rock and rustle speeds as angular speeds (rad/s) [tuned by eye:
/// WastelandShrub01 (rock 0.07, rustle 0.35) rocks about every 4 s and rustles about
/// once a second; trees with 1.0 and 1.0 about twice as fast]. How far trees move is
/// set in tree.wesl.
pub fn angular_speeds(rock: f32, rustle: f32) -> (f32, f32) {
    let tau = std::f32::consts::TAU;
    (tau * (0.2 + 0.6 * rock.max(0.0)), tau * (0.5 + 1.5 * rustle.max(0.0)))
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
pub fn leaf_indices(cards: &[(u32, Vec3)], k: usize) -> Vec<u32> {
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
pub struct TreeCache(pub HashMap<u32, Option<Arc<TreeVisual>>>);

impl TreeCache {
    /// Trees generated (the stress census).
    pub fn len(&self) -> usize {
        self.0.values().flatten().count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The sphere (centre, radius; the mesh's own units) holding every leaf card as the shadow
/// pass draws it: about the centre of the cards' places, out to the farthest place plus
/// a card's reach. A tree without cards gets radius 0 (no crown shadow).
pub fn crown_sphere(places: impl Iterator<Item = Vec3> + Clone, reach: f32) -> Vec4 {
    let (lo, hi) = places.clone().fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(lo, hi), p| (lo.min(p), hi.max(p)));
    if lo.x > hi.x {
        return Vec4::ZERO;
    }
    let centre = (lo + hi) * 0.5;
    let far = places.map(|p| p.distance(centre)).fold(0.0f32, f32::max);
    centre.extend(far + reach)
}

/// Leaf cards keep the part of their cell above this alpha (of 255), [`LEAF_PAD`] texels
/// wider: well under the cutoff (0.5), so the soft edge a multisampled view draws from the
/// alpha just under the cutoff (nvf_assets coverage.wesl) is kept, and a coarser mip,
/// which spreads the visible texels, loses at most a sliver at the card's edge.
pub const LEAF_CLEAR: u8 = 8;
pub const LEAF_PAD: f32 = 2.0;

/// Whether leaf cards are cut to their visible part (test aid
/// `NVF_PLAY_TEST_LEAF_CARDS=whole` keeps them whole).
pub fn trim_leaves() -> bool {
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
    pub fn add(&mut self, whole: f32, kept: f32) {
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
pub fn dim_colour(brightness: f32) -> [f32; 4] {
    let l = brightness.clamp(0.0, 1.0).powf(2.2);
    [l, l, l, 1.0]
}

/// `textures\trees\branches\<file name of the authored bark path, .dds>` (speedtree.md §6).
pub fn bark_texture(authored: &str) -> Option<String> {
    let name = authored.rsplit(['\\', '/']).next()?.trim();
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    (!stem.is_empty()).then(|| format!("textures\\trees\\branches\\{}.dds", stem.to_ascii_lowercase()))
}

pub fn bounds(points: impl Iterator<Item = [f32; 3]>, pad: f32) -> Aabb {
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
