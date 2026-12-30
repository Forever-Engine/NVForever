//! Distant trees: beyond the loaded cells, TREE references are drawn as their billboards
//! out to the Tree distance reach, at the start [`LodSettings::trees`](crate::lod::LodSettings)
//! (fTreeLoadDistance; below).
//!
//! The game ships no pre-built tree LOD [observed: no tree LOD meshes or lists in the
//! archives; every `.spt` has a billboard texture, `textures\trees\billboards\<stem>.dds`,
//! and TREE `BNAM` gives its size, world.md §2]. That distant trees are these billboards,
//! upright and turned towards the camera, out to fTreeLoadDistance, is [hypothesis: the
//! Launcher's presets set fTreeLoadDistance 0 / 25,000 / 26,000 / 40,000 from Low to Very
//! High, observed in the game folder's `low.ini` … `VeryHigh.ini`].
//!
//! Each cell whose closest point lies within the distance gets one mesh per TREE base:
//! a card per reference at its foot, BNAM width × height × the reference's scale, lit
//! with an up normal like the near billboards (world.rs). The cards turn in the vertex
//! shader (tree.wesl `TREE_BILLBOARD`), so the meshes never change. A loaded cell draws
//! its own trees; its billboards crossfade with it (fade.rs, the complementary pattern,
//! culled once the cell is fully drawn). Billboards cast and receive no shadows.
//!
//! The reach is the settings page's Tree distance part
//! ([`DrawDistances::trees`](crate::draw_distance::DrawDistances), #3016) of the distant
//! LOD's far limit ([`LodSettings::far`](crate::lod::LodSettings), `--lod-distance`), read
//! each frame ([`reach`]); the part starts at `--tree-distance`'s share of that limit
//! ([`start_part`]), so an untouched game reaches as the flag says, and `--tree-distance 0`
//! draws none whatever the part. When the reach changes the wanted cells are chosen again at
//! once, so billboards beyond a shortened reach go and those within a lengthened one are
//! built over the next frames, not at the next cell crossing.

use crate::lod::square_distance;
use crate::tree::{BillboardMaterial, TreeBillboards};
use crate::world::WorldData;
use bevy::asset::RenderAssetUsages;
use bevy::camera::primitives::Aabb;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy::tasks::Task;
use fnv_world::placed::{base_object, tree_billboard};
use fnv_world::{cell_of, CELL_SIZE};
use nvf_assets::model::ModelCtx;
use std::collections::HashMap;
use std::sync::Arc;

pub type Grid = (i32, i32);

/// Cells whose billboards are built per frame at most (nearest first).
pub const CELLS_PER_FRAME: usize = 24;

/// One TREE reference for its billboard: base, foot position (game space), scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub base: u32,
    pub pos: [f32; 3],
    pub scale: f32,
}

/// A TREE base's billboard: material and size (width, height).
pub type Board = Option<(Handle<BillboardMaterial>, [f32; 2])>;

/// The distant trees drawn, per cell.
#[derive(Default)]
pub struct DistantTrees {
    /// The camera's cell the cells were chosen for.
    pub centre: Option<Grid>,
    /// The reach the cells were chosen for.
    pub dist: f32,
    /// Cells wanted, nearest first.
    pub want: Vec<Grid>,
    /// TREE references per cell (enabled at the start), read once.
    pub cells: HashMap<Grid, Arc<Vec<Placed>>>,
    /// Cells whose references are being read on a read thread ([`READS_IN_FLIGHT`]).
    pub reading: HashMap<Grid, Task<Vec<Placed>>>,
    pub bases: HashMap<u32, Board>,
    pub drawn: HashMap<Grid, DrawnCell>,
    /// Trees drawn as distant billboards.
    pub count: usize,
}

pub struct DrawnCell {
    pub entities: Vec<Entity>,
    pub trees: usize,
    /// The fade step given (complement of the cell's).
    pub step: u8,
}

impl DistantTrees {
    /// Remove every billboard (LOD off, interiors, another worldspace).
    pub fn clear(&mut self, commands: &mut Commands) {
        for (_, d) in self.drawn.drain() {
            for e in d.entities {
                commands.entity(e).despawn();
            }
        }
        self.centre = None;
        self.want.clear();
        self.reading.clear();
        self.count = 0;
    }

    /// Take the reach now wanted: when it differs from the one the cells were chosen for,
    /// the choice is made again at the next update (even in the same camera cell). Returns
    /// the earlier reach when it changed.
    pub fn follow_reach(&mut self, dist: f32) -> Option<f32> {
        if self.dist == dist {
            return None;
        }
        let was = std::mem::replace(&mut self.dist, dist);
        self.centre = None;
        Some(was)
    }
}

/// The Tree distance slider's part of the distant LOD's far limit `far` in whole game
/// units. The slider ends at `far`, where the object blocks stop, so billboards never
/// stand beyond the buildings and rocks around them (the terrain reaches farther,
/// `LodSettings::terrain_reach`) [design, #3016, #3055].
pub fn part_reach(far: f32, part: f32) -> f32 {
    (far.max(0.0) * part.clamp(0.0, 1.0)).round()
}

/// The billboards' reach in game units: `part` of `far` ([`part_reach`]), none while
/// `--tree-distance` (`flag`) is 0 whatever the part.
pub fn reach(flag: f32, far: f32, part: f32) -> f32 {
    if flag <= 0.0 {
        0.0
    } else {
        part_reach(far, part)
    }
}

/// The slider's part at the start: `--tree-distance`'s share of `far`, a flag beyond `far`
/// taken as `far` (the part 1), so an untouched slider reaches as the flag says. 0 when
/// either is 0 (no billboards, or no distant LOD to stand on).
pub fn start_part(flag: f32, far: f32) -> f32 {
    if far <= 0.0 {
        0.0
    } else {
        flag.clamp(0.0, far) / far
    }
}

/// The cells within `dist` of `p` (closest point), nearest first.
pub fn cells_within(p: Vec2, dist: f32) -> Vec<Grid> {
    if dist <= 0.0 {
        return Vec::new();
    }
    let r = (dist / CELL_SIZE).ceil() as i32 + 1;
    let c = cell_of(p.x, p.y);
    let mut out: Vec<(f32, Grid)> = (-r..=r)
        .flat_map(|dx| (-r..=r).map(move |dy| (c.0 + dx, c.1 + dy)))
        .map(|g| (square_distance(p, g, 1), g))
        .filter(|(d, _)| *d < dist)
        .collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    out.into_iter().map(|(_, g)| g).collect()
}

/// Whether base `b` is a tree the distant billboards draw (a TREE with a SpeedTree), for a
/// reference `enabled` at the start ([`distant_tree_enabled`]); the full-detail ring draws
/// exactly these trees in full (full_detail.rs).
pub fn distant_tree(b: &fnv_world::placed::BaseObject, enabled: bool) -> bool {
    &b.sig == b"TREE" && b.is_speedtree() && distant_tree_enabled(enabled)
}

/// The billboards' enable rule: the state at the start, not the game's now.
pub fn distant_tree_enabled(enabled_at_start: bool) -> bool {
    enabled_at_start
}

/// Whether placed reference `p` of base `b` is a tree the distant billboards draw, and so
/// the one the full-detail ring draws in full (full_detail.rs): a [`distant_tree`] that is
/// no imposter (drawn by region, imposters.rs) and no primitive (editor-only), enabled at
/// the start. The one rule both use, so they cannot drift apart.
pub fn distant_tree_ref(p: &fnv_world::placed::Placement, b: &fnv_world::placed::BaseObject, enabled_at_start: bool) -> bool {
    !p.imposter && p.draws_base_model() && distant_tree(b, enabled_at_start)
}

/// [design] Cells whose TREE references are read at once on the read pool
/// (docs/design/streaming-hitches.md §3.5): two frames' worth of [`CELLS_PER_FRAME`], so
/// the cards always have cells to be built from.
pub const READS_IN_FLIGHT: usize = 48;

/// The references of an exterior cell: its own and the persistent ones standing in it.
pub fn cell_refs(world: &WorldData, g: Grid) -> Vec<u32> {
    let mut refs: Vec<u32> = world.grid_cell(g).map(|c| c.refs.clone()).unwrap_or_default();
    if let Some(p) = world.persistent_by_grid.get(&g) {
        refs.extend(p);
    }
    refs
}

/// The TREE references among `refs` that are enabled at the start. Reads the load order's
/// records only, so it runs on a read thread ([`update_distant_trees`]): it took up to
/// 5 ms of a frame for a step's cells on the main thread [observed 2026-11-20,
/// `profile hitch`: `treelod::update_distant_trees`].
pub fn trees_of(lo: &fnv_esm::LoadOrder, schema: &fnv_esm::Schema, index: &fnv_world::WorldIndex, refs: &[u32]) -> Vec<Placed> {
    let mut out = Vec::new();
    let mut bases: HashMap<u32, Option<fnv_world::placed::BaseObject>> = HashMap::new();
    for &r in refs {
        let Some(p) = index.placement(lo, schema, r) else { continue };
        let Some(base) = p.base else { continue };
        let b = bases.entry(base).or_insert_with(|| base_object(lo, schema, base).filter(|b| distant_tree(b, true)));
        if b.as_ref().is_some_and(|b| distant_tree_ref(&p, b, crate::world::enabled(lo, schema, &p, 0))) {
            out.push(Placed { base, pos: p.position, scale: p.scale });
        }
    }
    out
}

/// One mesh of upright cards (tree.wesl `TREE_BILLBOARD`) for `trees`, positions relative
/// to `origin`: per card four vertices at the foot, UV_1 = corner offset (x right, y
/// up), UV_0 = the billboard picture (v = 1 at the bottom). Returns the mesh and its
/// bounds in the same space.
pub fn cards(trees: &[Placed], origin: Vec3, [w, h]: [f32; 2]) -> (Mesh, Aabb) {
    let n = trees.len();
    let (mut pos, mut uv, mut corner, mut idx) = (Vec::with_capacity(4 * n), Vec::with_capacity(4 * n), Vec::with_capacity(4 * n), Vec::with_capacity(6 * n));
    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for t in trees {
        let foot = Vec3::from_array(t.pos) - origin;
        let (hw, ht) = (w / 2.0 * t.scale, h * t.scale);
        lo = lo.min(foot - Vec3::new(hw, hw, 0.0));
        hi = hi.max(foot + Vec3::new(hw, hw, ht));
        let first = pos.len() as u32;
        // Bottom left, bottom right, top right, top left: counter-clockwise on screen.
        for (cx, cy, u, v) in [(-hw, 0.0, 0.0, 1.0), (hw, 0.0, 1.0, 1.0), (hw, ht, 1.0, 0.0), (-hw, ht, 0.0, 0.0)] {
            pos.push(foot.to_array());
            corner.push([cx, cy]);
            uv.push([u, v]);
        }
        idx.extend([first, first + 1, first + 2, first, first + 2, first + 3]);
    }
    if lo.x > hi.x {
        (lo, hi) = (Vec3::ZERO, Vec3::ZERO);
    }
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
    // Lit like the ground under it, as the near billboards (world.rs).
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0, 0.0, 1.0]; 4 * n]);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, corner);
    mesh.insert_indices(Indices::U32(idx));
    (mesh, Aabb::from_min_max(lo, hi))
}

pub fn board(world: &WorldData, base: u32, models: &mut ModelCtx, materials: &mut Assets<BillboardMaterial>) -> Board {
    let (size, tex) = tree_billboard(world.lo, world.schema, base)?;
    let a = &mut *models;
    let image = a.textures.get(&tex, true, &a.data, &mut a.images, a.formats.as_deref())?;
    let mat = materials.add(BillboardMaterial {
        base: StandardMaterial {
            base_color_texture: Some(image),
            alpha_mode: AlphaMode::Mask(0.5),
            cull_mode: None,
            perceptual_roughness: 0.9,
            reflectance: 0.1,
            ..default()
        },
        extension: TreeBillboards::default(),
    });
    Some((mat, size))
}
