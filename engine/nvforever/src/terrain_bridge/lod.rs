//! Host systems and integration tests for nvf_terrain::lod.

pub(crate) use nvf_terrain::lod::*;
use crate::fade;
use crate::lodgen;
use crate::world::{bevy_to_game, WorldData, WorldRoot};
#[cfg(test)]
use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::VisibilityRange;
use bevy::image::{CompressedImageFormats, ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
#[cfg(test)]
use bevy::math::Affine3A;
#[cfg(test)]
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;
use fnv_world::{cell_of, CELL_SIZE};
use nvf_assets::model::ModelCtx;
use nvf_assets::texture::dds_image;
use nvf_assets::{nif_material, NifMaterial, PreparedModel};
#[cfg(test)]
use nvf_assets::PreparedShape;
use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::Arc;

#[derive(Resource)]
pub struct LodState {
    pub settings: LodSettings,
    pub enabled: bool,
    world_name: String,
    /// The south-west cells of the world's LOD grids ([`lod_grids`]): the terrain's, and
    /// the object blocks'.
    origin: Grid,
    block_origin: Grid,
    /// The camera's cell the drawn chunks were chosen for.
    centre: Option<Grid>,
    /// Terrain chunks and object-block squares chosen for `centre`.
    chosen: Vec<Chunk>,
    squares: Vec<Grid>,
    /// Counts the times `chosen` was replaced (water.rs redoes its cells when it moves).
    choice: u64,
    terrain: HashMap<Chunk, TerrainEntities>,
    /// Chunks no longer chosen, kept drawn until every chosen chunk over their area is
    /// spawned: those wait for their models on worker threads, and dropping the old ones
    /// at once left holes in the distant terrain meanwhile (#1052 review).
    outgoing: HashMap<Chunk, TerrainEntities>,
    block_entities: HashMap<Grid, BlockEntities>,
    /// Shading-fixed meshes of whole (untrimmed) game terrain chunks, per chunk and shape.
    meshes: HashMap<Chunk, Vec<Option<Handle<Mesh>>>>,
    /// Object blocks split by cell, for squares with loaded cells.
    pieces: HashMap<Grid, Pieces>,
    /// Frames in a row each square still waiting for its new or changed block was put off
    /// by the budget (cleared when its block goes in or it leaves the range).
    put_off_runs: HashMap<Grid, usize>,
    /// Generated terrain near the camera (docs/design/generated-lod.md); `None`: off.
    pub gen: Option<GenState>,
    /// Distant tree billboards (treelod.rs).
    pub trees: crate::treelod::DistantTrees,
    /// Game terrain chunks drawn (and per level, finest first), generated terrain
    /// chunks and object blocks drawn.
    pub chunks: usize,
    pub levels: [usize; 4],
    pub generated: usize,
    pub blocks: usize,
    /// Terrain chunks spawned anew since the start (shadow_probe.rs).
    pub terrain_rebuilds: usize,
    /// What the object-block loop did since the start (logged at the exit).
    pub block_stats: BlockStats,
    /// What the diffuse checks did since the start (#3096, logged at the exit).
    pub surfaces: SurfaceStats,
    /// Chunks already logged as drawn with the fallback colour, and as drawn while a
    /// diffuse was still on its way.
    warned: HashSet<Chunk>,
    unguarded: HashSet<Chunk>,
}

impl LodState {
    /// What the distant land holds, for the memory budget's log (#5439): `land of <world>:
    /// <n> terrain chunks (<m> outgoing), <b> object blocks, meshes of <k> chunks`.
    pub fn held_text(&self) -> String {
        format!(
            "land of {}: {} terrain chunks ({} outgoing), {} object blocks, meshes of {} chunks",
            if self.world_name.is_empty() { "none" } else { &self.world_name },
            self.terrain.len(),
            self.outgoing.len(),
            self.block_entities.len(),
            self.meshes.len()
        )
    }

    /// The terrain chunks' entities (shadow_probe.rs).
    pub fn terrain_entities(&self) -> impl Iterator<Item = Entity> + '_ {
        self.terrain.values().chain(self.outgoing.values()).flat_map(|t| t.entities.iter().copied())
    }

    /// The terrain chunks chosen for the camera's cell ([`select_chunks`]; none while
    /// distant LOD is off or before the first update). Distant water (water.rs) covers
    /// the cells under them, so it ends where the terrain does.
    pub fn chosen_chunks(&self) -> &[Chunk] {
        &self.chosen
    }

    /// Changes whenever [`LodState::chosen_chunks`] is replaced.
    pub fn choice(&self) -> u64 {
        self.choice
    }

    /// Tests: the chunks `update_lod` would have chosen (counts as a new choice).
    #[cfg(test)]
    pub fn choose_for_test(&mut self, chunks: Vec<Chunk>) {
        self.chosen = chunks;
        self.choice += 1;
    }
}

/// What each level-4 square's object block holds, by cell: bit `y * 4 + x` of its mask
/// ([`chunk_bit`]) is set when the block's segment for that cell is not empty (#3014; read
/// by `crate::distant_objects`, which leaves a reference to the block when the block may
/// hold it). A square is known once its block has been prepared for drawing
/// ([`update_lod`]): a square without a block file, or whose file did not load, holds
/// nothing (mask 0); a block shape without usable segments counts as holding every cell
/// ([`segment_mask`]). Unknown until then [design].
#[derive(Resource, Default)]
pub struct BlockContents {
    /// The LOD files' worldspace name and object-block grid origin the masks are of.
    world: String,
    origin: Grid,
    squares: HashMap<Grid, u16>,
    /// Counts the changes (a settled distant frame compares it).
    rev: u64,
}

impl BlockContents {
    /// Whether the object block of cell `c`'s square has a non-empty segment for `c`;
    /// `None` while that block is not known yet.
    pub fn segment(&self, c: Grid) -> Option<bool> {
        let (sq, bit) = chunk_bit(c, self.origin);
        self.squares.get(&sq).map(|m| m & bit != 0)
    }

    /// Square `sq` holds the cells of `mask`, for other modules' tests.
    #[cfg(test)]
    pub(crate) fn set_for_test(&mut self, sq: Grid, mask: u16) {
        self.set(sq, mask);
    }

    /// Counts the changes of the masks.
    pub fn rev(&self) -> u64 {
        self.rev
    }

    /// The masks known (squares).
    #[cfg(test)]
    pub fn known(&self) -> usize {
        self.squares.len()
    }

    /// Forget everything when the LOD files change (another worldspace's).
    fn follow(&mut self, world: &str, origin: Grid) {
        if self.world != world || self.origin != origin {
            self.world = world.to_string();
            self.origin = origin;
            self.squares.clear();
            self.rev += 1;
        }
    }

    /// Square `sq` (its south-west cell) holds the cells of `mask`.
    fn set(&mut self, sq: Grid, mask: u16) {
        if self.squares.insert(sq, mask) != Some(mask) {
            self.rev += 1;
        }
    }
}

/// [design] The share of [`REBUILD_BUDGET_MS`] object blocks get for themselves when terrain
/// has spent the frame's budget (1 ms at 60 fps). Most blocks take a small part of a
/// millisecond, so one block a frame, as before, left a row of new squares waiting a frame
/// for each square nearer than them: up to 43 frames in a row on a GTX 1050 (#10534).
const BLOCK_SHARE: f32 = 0.25;

/// Whether an object block waits for a later frame: `blocks` were built in this one, taking
/// `blocks_ms`, and terrain and blocks together have taken `spent_ms` of `budget_ms`. The
/// first block always goes through; the next ones while the frame's budget lasts, or their
/// own share of it ([`BLOCK_SHARE`]).
fn block_waits(blocks: usize, blocks_ms: f32, spent_ms: f32, budget_ms: f32) -> bool {
    blocks > 0 && spent_ms >= budget_ms && blocks_ms >= budget_ms * BLOCK_SHARE
}

impl LodState {
    pub fn new(world: &WorldData, settings: LodSettings, enabled: bool, gen: Option<GenState>) -> LodState {
        // A child with Use LOD Data shows its parent's files (`WorldIndex::lod_world`, #2345).
        let name = world.index.worldspaces[&world.index.lod_world(world.world)].edid.clone().unwrap_or_default().to_ascii_lowercase();
        LodState {
            settings,
            enabled,
            world_name: name,
            origin: (0, 0),
            block_origin: (0, 0),
            centre: None,
            chosen: Vec::new(),
            squares: Vec::new(),
            choice: 0,
            terrain: HashMap::new(),
            outgoing: HashMap::new(),
            block_entities: HashMap::new(),
            meshes: HashMap::new(),
            pieces: HashMap::new(),
            put_off_runs: HashMap::new(),
            gen,
            trees: Default::default(),
            chunks: 0,
            levels: [0; 4],
            generated: 0,
            blocks: 0,
            terrain_rebuilds: 0,
            block_stats: BlockStats::default(),
            surfaces: SurfaceStats::default(),
            warned: HashSet::new(),
            unguarded: HashSet::new(),
        }
    }

    /// The world's LOD grids ([`lod_grids`]).
    pub fn with_grids(mut self, grids: LodGrids) -> LodState {
        self.origin = grids.terrain;
        self.block_origin = grids.blocks;
        self
    }

    /// Generated chunks still baking (0 when generation is off).
    pub fn gen_pending(&self) -> usize {
        self.gen.as_ref().map_or(0, GenState::pending)
    }

    /// Turn distant LOD on or off (off: its entities are removed now).
    pub fn set_enabled(&mut self, commands: &mut Commands, enabled: bool) {
        self.enabled = enabled;
        self.centre = None;
        self.chosen.clear();
        self.choice += 1;
        for (_, t) in self.terrain.drain().chain(self.outgoing.drain()) {
            despawn_all(commands, t.entities);
        }
        for (_, b) in self.block_entities.drain() {
            despawn_all(commands, b.entities.into_iter().chain(b.pieces.into_iter().map(|(_, e)| e)));
        }
        self.trees.clear(commands);
        self.chunks = 0;
        self.levels = [0; 4];
        self.generated = 0;
        self.blocks = 0;
    }

    /// Terrain chunks drawn per level, for the overlay and logs.
    pub fn describe(&self) -> String {
        let l = self.levels;
        format!("LOD chunks {} (levels 4/8/16/32: {}/{}/{}/{}) generated {} (baking {}) blocks {} trees {}", self.chunks, l[0], l[1], l[2], l[3], self.generated, self.gen_pending(), self.blocks, self.trees.count)
    }

    fn terrain_path(&self, (l, x, y): Chunk) -> String {
        format!("meshes\\landscape\\lod\\{0}\\{0}.level{l}.x{x}.y{y}.nif", self.world_name)
    }

    fn block_path(&self, x: i32, y: i32) -> String {
        block_path(&self.world_name, x, y)
    }
}

/// Distant LOD each frame. The cells it gives way to are the loaded ones and, with the
/// full-detail ring on, the ring's (`crate::full_detail::DrawnCells`): both cut the LOD
/// terrain out and hide their object-block segments alike.
#[allow(clippy::too_many_arguments)]
pub fn update_lod(
    mut commands: Commands,
    drawn: crate::full_detail::DrawnCells,
    mut lod: ResMut<LodState>,
    root: Query<Entity, With<WorldRoot>>,
    camera: Query<&GlobalTransform, crate::fly::WorldCamera>,
    mut models: ModelCtx,
    pace: Res<crate::stream_pace::StreamPace>,
    mut contents: ResMut<BlockContents>,
) {
    if !lod.enabled {
        return;
    }
    contents.follow(&lod.world_name, lod.block_origin);
    let (Ok(root), Ok(cam)) = (root.single(), camera.single()) else { return };
    let update_started = std::time::Instant::now();
    let g = bevy_to_game(cam.translation());
    let c = cell_of(g.x, g.y);
    // Terrain square indices on the world's LOD grid (`origin`); the object blocks' squares
    // are on their own (`block_origin`).
    let o = lod.origin;
    let bo = lod.block_origin;
    let centre_chunk = ((c.0 - o.0).div_euclid(LEVEL), (c.1 - o.1).div_euclid(LEVEL));
    poll_generated(&mut lod, &mut models);
    let gen_radius = lod.gen.as_ref().map_or(-1, |g| g.radius);
    let near_gen = move |&(x, y): &Grid| ((x - o.0).div_euclid(LEVEL) - centre_chunk.0).abs().max(((y - o.1).div_euclid(LEVEL) - centre_chunk.1).abs()) <= gen_radius;
    if lod.centre != Some(c) {
        lod.centre = Some(c);
        let p = g.truncate();
        let s = lod.settings;
        lod.chosen = select_chunks(p, &s, o);
        lod.choice += 1;
        lod.squares = block_squares(p, &s, bo);
        let finest: Vec<Grid> = lod.chosen.iter().filter(|ch| ch.0 == LEVEL).map(|ch| (ch.1, ch.2)).filter(near_gen).collect();
        schedule_generated(&mut lod, centre_chunk, &finest);
        let chosen: HashSet<Chunk> = lod.chosen.iter().copied().collect();
        let squares: HashSet<Grid> = lod.squares.iter().copied().collect();
        lod.meshes.retain(|ch, _| chosen.contains(ch));
        lod.pieces.retain(|sq, _| squares.contains(sq));
        lod.put_off_runs.retain(|sq, _| squares.contains(sq));
        let gone: Vec<Chunk> = lod.terrain.keys().filter(|ch| !chosen.contains(ch)).copied().collect();
        for ch in gone {
            if let Some(t) = lod.terrain.remove(&ch) {
                lod.outgoing.insert(ch, t);
            }
        }
        // Outgoing chunks chosen again are drawn as they were (their key is checked below).
        let back: Vec<Chunk> = lod.outgoing.keys().filter(|ch| chosen.contains(ch)).copied().collect();
        for ch in back {
            if let Some(t) = lod.outgoing.remove(&ch) {
                lod.terrain.insert(ch, t);
            }
        }
        let gone: Vec<Grid> = lod.block_entities.keys().filter(|sq| !squares.contains(sq)).copied().collect();
        for sq in gone {
            if let Some(b) = lod.block_entities.remove(&sq) {
                despawn_all(&mut commands, b.entities.into_iter().chain(b.pieces.into_iter().map(|(_, e)| e)));
            }
        }
    }
    // Which cells are drawn (loaded, or the full-detail ring's), and which are fully
    // drawn, per level-4 square.
    let full: HashSet<Grid> = drawn.full();
    let masks = block_masks(&drawn.cells(true), bo);
    let mut changed = false;
    let started = std::time::Instant::now();
    let mut rebuilt = 0usize;
    // Above 60 fps a frame gets the same share of itself (stream_pace.rs).
    let budget_ms = pace.time(std::time::Duration::from_secs_f32(REBUILD_BUDGET_MS / 1000.0)).as_secs_f32() * 1000.0;
    let over_budget = |rebuilt: usize| rebuilt > 0 && started.elapsed().as_secs_f32() * 1000.0 >= budget_ms;
    let chosen = std::mem::take(&mut lod.chosen);
    for &chunk in &chosen {
        let mut cut: Vec<Grid> = full.iter().filter(|&&c| in_chunk(c, chunk)).copied().collect();
        cut.sort_unstable();
        let generated = chunk.0 == LEVEL
            && near_gen(&(chunk.1, chunk.2))
            && lod.gen.as_ref().is_some_and(|g| g.ready.contains_key(&(chunk.1, chunk.2)));
        let key = TerrainKey { full: cut, generated };
        if lod.terrain.get(&chunk).is_some_and(|t| t.key == key) {
            continue;
        }
        // The game's chunk model is prepared on a worker thread, as object blocks' are
        // (below), and its diffuse textures must be in the image store (#3096); the old
        // chunk stays drawn until they are. A missing diffuse is drawn with the fallback
        // colour (spawn_terrain).
        if !generated {
            let tp = lod.terrain_path(chunk);
            if models.data.vfs.exists(&tp) {
                let Some(model) = models.model_with_cpu_ready(&tp) else {
                    lod.block_stats.terrain_waited += 1;
                    continue;
                };
                // A model that did not load draws nothing, as before.
                let trim = (!key.full.is_empty()).then_some(&full);
                let surface = model.as_deref().map_or(Surface::Empty, |m| chunk_surface(m, &models.materials, &models.images, trim));
                if !admit(&surface) {
                    lod.surfaces.texture_waits += 1;
                    continue;
                }
            }
        }
        if over_budget(rebuilt) {
            break;
        }
        rebuilt += 1;
        if let Some(old) = lod.terrain.remove(&chunk) {
            despawn_all(&mut commands, old.entities);
        }
        let spawned = spawn_terrain(&mut commands, root, &mut lod, &mut models, chunk, key, &full);
        lod.terrain.insert(chunk, spawned);
        lod.terrain_rebuilds += 1;
        changed = true;
    }
    // Drop the outgoing chunks whose area the chosen chunks now cover.
    if !lod.outgoing.is_empty() {
        let terrain = &lod.terrain;
        let done: Vec<Chunk> = lod.outgoing.keys().copied().filter(|&o| covered(o, &chosen, |ch| terrain.contains_key(ch))).collect();
        for ch in done {
            if let Some(t) = lod.outgoing.remove(&ch) {
                despawn_all(&mut commands, t.entities);
            }
        }
        let kept = lod.outgoing.len();
        let st = &mut lod.block_stats;
        st.outgoing_frames += 1;
        st.outgoing_most = st.outgoing_most.max(kept);
    }
    lod.chosen = chosen;
    let squares = std::mem::take(&mut lod.squares);
    let ms = |t: std::time::Instant| t.elapsed().as_secs_f32() * 1000.0;
    let blocks_started = std::time::Instant::now();
    let mut blocks_this_frame = 0usize;
    let mut waiting = 0usize;
    for &sq in &squares {
        let (full_mask, present) = masks.get(&sq).copied().unwrap_or_default();
        let key = BlockKey { full: full_mask, present };
        let steps: [u8; CELLS] = match present {
            0 => [0; CELLS],
            _ => std::array::from_fn(|i| fade::step(drawn.block_level(chunk_cell(sq, i)))),
        };
        match lod.block_entities.get_mut(&sq) {
            Some(b) if b.key == key => {
                // The same cells: only the per-cell parts' fade steps move.
                for &(i, e) in &b.pieces {
                    if b.steps[i] != steps[i] {
                        commands.entity(e).insert(fade::complement(steps[i]));
                    }
                }
                b.steps = steps;
                if !lod.put_off_runs.is_empty() {
                    lod.put_off_runs.remove(&sq);
                }
            }
            b => {
                let had = b.is_some();
                // The block's model is prepared on a worker thread: until it is, a changed
                // block stays as it is and a new square stays empty (tried again next
                // frame, as nothing marks it done). Loading it here took up to a second
                // for a row of squares coming into range (#1038), and one cold block
                // could still overrun the budget below (#1048).
                let bp = lod.block_path(sq.0, sq.1);
                // Over the budget: only ask for the model (taking a finished one in costs
                // main-thread time too), and wait for a later frame. New squares used to
                // skip the budget (#1038); waiting costs a little more pop-in at the
                // view's edge, nearest squares first (`squares` is sorted). The first
                // block of the frame goes through whatever terrain spent above (#1058),
                // and more of them within the blocks' own share (`block_waits`, #10534).
                if block_waits(blocks_this_frame, ms(blocks_started), ms(started), budget_ms) {
                    if models.data.vfs.exists(&bp) {
                        models.request_model_with_cpu(&bp);
                    }
                    let run = lod.put_off_runs.entry(sq).or_default();
                    *run += 1;
                    let run = *run;
                    let st = &mut lod.block_stats;
                    st.put_off += 1;
                    st.longest_put_off = st.longest_put_off.max(run);
                    waiting += 1;
                    continue;
                }
                let model = match models.data.vfs.exists(&bp).then(|| models.model_with_cpu_ready(&bp)) {
                    None => None,
                    Some(Some(m)) => m,
                    Some(None) => {
                        lod.block_stats.waited += 1;
                        waiting += 1;
                        continue;
                    }
                };
                lod.put_off_runs.remove(&sq);
                // What the block holds by cell, for the distant objects (#3014).
                contents.set(sq, model.as_ref().map_or(0, |m| segment_mask(m.shapes.iter().map(|s| s.segments.as_slice()))));
                if had {
                    lod.block_stats.rebuilt += 1;
                } else {
                    lod.block_stats.spawned += 1;
                }
                rebuilt += 1;
                blocks_this_frame += 1;
                if let Some(old) = lod.block_entities.remove(&sq) {
                    despawn_all(&mut commands, old.entities.into_iter().chain(old.pieces.into_iter().map(|(_, e)| e)));
                }
                let spawned = spawn_block(&mut commands, root, &mut lod, &mut models, model, sq, key, steps);
                lod.block_entities.insert(sq, spawned);
                changed = true;
            }
        }
    }
    lod.squares = squares;
    if rebuilt > 0 {
        pace.spent(started.elapsed());
    }
    let (blocks_ms, update_ms) = (ms(blocks_started), ms(update_started));
    let st = &mut lod.block_stats;
    st.most_in_frame = st.most_in_frame.max(blocks_this_frame);
    st.waiting_now = waiting;
    st.blocks_slowest_ms = st.blocks_slowest_ms.max(blocks_ms);
    st.update_slowest_ms = st.update_slowest_ms.max(update_ms);
    st.slow_updates += usize::from(update_ms > SLOW_UPDATE_MS);
    if changed {
        let game = |t: &&TerrainEntities| t.drawn == Some(false);
        lod.chunks = lod.terrain.values().filter(game).count();
        lod.levels = std::array::from_fn(|i| lod.terrain.iter().filter(|(ch, t)| ch.0 == LEVELS[i] && t.drawn.is_some()).count());
        lod.generated = lod.terrain.values().filter(|t| t.drawn == Some(true)).count();
        lod.blocks = lod.block_entities.values().filter(|b| b.drawn).count();
    }
}

fn spawn_entity(commands: &mut Commands, root: Entity, mesh: Handle<Mesh>, material: Handle<NifMaterial>, t: Transform, fade: Option<VisibilityRange>) -> Entity {
    let e = commands.spawn((Mesh3d(mesh), MeshMaterial3d(material), t)).id();
    if let Some(r) = fade {
        commands.entity(e).insert(r);
    }
    commands.entity(root).add_child(e);
    e
}

/// Spawn one terrain chunk: generated when ready (level 4), else the game's.
fn spawn_terrain(
    commands: &mut Commands,
    root: Entity,
    lod: &mut LodState,
    models: &mut ModelCtx,
    chunk: Chunk,
    key: TerrainKey,
    full: &HashSet<Grid>,
) -> TerrainEntities {
    let (level, cx, cy) = chunk;
    let overlaps = !key.full.is_empty();
    let mut out = TerrainEntities { entities: Vec::new(), key, drawn: None };
    let generated = lod.gen.as_ref().filter(|_| out.key.generated);
    if let Some((gen, gc)) = generated.and_then(|g| g.ready.get(&(cx, cy)).map(|c| (g, c))) {
        let mesh = if overlaps {
            // Cell-aligned, so loaded cells are cut out exactly.
            let keep: Vec<bool> = (0..CELLS).map(|i| !out.key.full.contains(&chunk_cell((cx, cy), i))).collect();
            let hs: Vec<Option<&[f32]>> = gc.heights.iter().map(|h| h.as_deref()).collect();
            lodgen::chunk_mesh(&hs, &keep, gen.job.params.step).map(|m| models.meshes.add(m))
        } else {
            gc.full.clone()
        };
        if let Some(m) = mesh {
            let t = Transform::from_translation(Vec3::new(cx as f32 * CELL_SIZE, cy as f32 * CELL_SIZE, 0.0));
            out.entities.push(spawn_entity(commands, root, m, gc.material.clone(), t, None));
        }
        out.drawn = Some(true);
        return out;
    }
    let tp = lod.terrain_path(chunk);
    // Chunks exist only inside the worldspace's LOD grid; skip the rest quietly.
    let Some(model) = models.data.vfs.exists(&tp).then(|| models.model_with_cpu(&tp)).flatten() else { return out };
    let skirt = skirt_depth(level);
    if !overlaps && !lod.meshes.contains_key(&chunk) {
        // The GPU mesh cannot be read back once uploaded; derive from the CPU copy.
        let fixed = model
            .shapes
            .iter()
            .map(|s| s.cpu.as_deref().and_then(|m| terrain_mesh(m, None, skirt)).map(|m| models.meshes.add(m)))
            .collect();
        lod.meshes.insert(chunk, fixed);
    }
    for (i, s) in model.shapes.iter().enumerate() {
        let st = model.root * s.transform;
        let mesh = if overlaps {
            let Some(m) = s.cpu.as_deref() else { continue };
            let Some(t) = terrain_mesh(m, Some((&st, full)), skirt) else { continue };
            models.meshes.add(t)
        } else {
            let Some(Some(m)) = lod.meshes[&chunk].get(i) else { continue };
            m.clone()
        };
        // Push LOD terrain behind loaded terrain where both exist. Its normal map is
        // in model space (green = north, module docs), so it must not get the
        // green flip that tangent-space NIF normal maps need. Under Physical lighting,
        // align unflagged terrain chunks with loaded and generated terrain roughness
        // and reflectance (#6158), and mark it as LOD terrain for the Physical
        // macro/strata breakup (#6176).
        let physical = nvf_assets::authored::physical_pbr();
        if models.materials.get(&s.material).is_some_and(|m| lod_terrain_material_needs_setup(m, physical)) {
            if let Some(mut mat) = models.materials.get_mut(&s.material) {
                apply_lod_terrain_surface(&mut mat, physical);
            }
        }
        // A missing diffuse would draw white: the fallback colour instead (#3096). The gate
        // in `update_lod` leaves none still on its way; one would be counted (0 expected).
        let material = match diffuse_of(models.materials.get(&s.material), &models.images) {
            Diffuse::Ready => s.material.clone(),
            Diffuse::Missing => {
                let Some(h) = fallback_for(&mut models.materials, &s.material) else { continue };
                lod.surfaces.fallback_shapes += 1;
                if lod.warned.insert(chunk) {
                    lod.surfaces.fallback_chunks += 1;
                    // What the entity is bound to, read back from the store.
                    let bound = models.materials.get(&h).map_or_else(|| "not in the store".to_string(), |m| describe_base(&m.base));
                    let missing = s.missing_diffuse.as_deref().map_or_else(
                        || "no diffuse named".to_string(),
                        |raw| texture_failure(&models.textures.failures, &nvf_assets::texture::resolved_path(raw, |p| models.data.vfs.exists(p))),
                    );
                    warn!("distant LOD: terrain chunk level {level} x{cx} y{cy} drawn with the fallback colour (shape {i} bound to {bound}): {missing}");
                }
                h
            }
            Diffuse::Loading => {
                lod.surfaces.drawn_without_diffuse += 1;
                if lod.unguarded.insert(chunk) {
                    warn!("distant LOD: terrain chunk level {level} x{cx} y{cy} drawn without its diffuse texture (shape {i}, still loading)");
                }
                s.material.clone()
            }
        };
        out.entities.push(spawn_entity(commands, root, mesh, material, Transform::from_matrix(Mat4::from(st)), None));
    }
    out.drawn = Some(false);
    out
}

/// Spawn one square's object block: whole, or by cell where cells are loaded. Every part
/// keeps a crossfade range (fully drawn at rest), so switching between the two needs no
/// other pipeline.
#[allow(clippy::too_many_arguments)]
fn spawn_block(
    commands: &mut Commands,
    root: Entity,
    lod: &mut LodState,
    models: &mut ModelCtx,
    model: Option<Arc<PreparedModel>>,
    (cx, cy): Grid,
    key: BlockKey,
    steps: [u8; CELLS],
) -> BlockEntities {
    let mut out = BlockEntities { key, steps, ..default() };
    let Some(model) = model else { return out };
    // Under Physical lighting, align unflagged distant LOD object blocks (rocks, cliffs,
    // buildings, and static LOD trees) with distant LOD terrain so they do not catch a
    // grazing sheen next to the hills (#6158). Keep block depth_bias and flip_normal_map_y.
    let physical = nvf_assets::authored::physical_pbr();
    for s in &model.shapes {
        if models.materials.get(&s.material).is_some_and(|m| lod_surface_needs_matte(m, physical)) {
            if let Some(mut mat) = models.materials.get_mut(&s.material) {
                apply_lod_matte_surface(&mut mat, physical);
            }
        }
    }
    if key.present == 0 {
        for s in &model.shapes {
            let t = Transform::from_matrix(Mat4::from(model.root * s.transform));
            out.entities.push(spawn_entity(commands, root, s.mesh.clone(), s.material.clone(), t, Some(fade::complement(0))));
        }
        out.drawn = !model.shapes.is_empty();
        return out;
    }
    let pieces = lod.pieces.entry((cx, cy)).or_insert_with(|| split_block(&model, (cx, cy), &mut models.meshes));
    for (i, parts) in pieces.iter().enumerate() {
        if key.full & (1 << i) != 0 {
            continue;
        }
        for (mesh, material, t) in parts {
            let e = spawn_entity(commands, root, mesh.clone(), material.clone(), *t, Some(fade::complement(steps[i])));
            out.pieces.push((i, e));
        }
    }
    out.drawn = !out.pieces.is_empty();
    out
}

/// Queue bakes for the generated chunks `want` (level-4 squares chosen near the camera),
/// nearest first; forget waiting ones no longer wanted (but near) and ready ones far behind.
fn schedule_generated(lod: &mut LodState, centre_chunk: Grid, want: &[Grid]) {
    let o = lod.origin;
    let Some(gen) = lod.gen.as_mut() else { return };
    let gr = gen.radius;
    let index = move |(x, y): Grid| ((x - o.0).div_euclid(LEVEL), (y - o.1).div_euclid(LEVEL));
    let dist = |&ch: &Grid| {
        let (x, y) = index(ch);
        (x - centre_chunk.0).abs().max((y - centre_chunk.1).abs())
    };
    gen.ready.retain(|ch, _| dist(ch) <= gr + 2);
    for &ch in want {
        if !gen.ready.contains_key(&ch) && !gen.skip.contains(&ch) && gen.job.left_to_mod(ch) {
            gen.skip.insert(ch);
            if !gen.told_of_mod {
                gen.told_of_mod = true;
                info!("lodgen: a mod ships its own distant ground (e.g. chunk {ch:?}); leaving those chunks to it (--lodgen-over-mods generates over them)");
            }
        }
    }
    let mut order: Vec<(i32, Grid)> = want
        .iter()
        .map(|&ch| {
            let (x, y) = index(ch);
            let (dx, dy) = (x - centre_chunk.0, y - centre_chunk.1);
            (dx * dx + dy * dy, ch)
        })
        .collect();
    order.sort();
    let mut queue: Vec<Grid> = order.into_iter().map(|(_, ch)| ch).filter(|ch| !gen.ready.contains_key(ch) && !gen.skip.contains(ch)).collect();
    // Bakes of the camera's and neighbouring squares stay queued, last, while unchosen.
    let wanted: HashSet<Grid> = queue.iter().copied().collect();
    let mut near: Vec<Grid> = gen.pending.iter().copied().filter(|ch| !wanted.contains(ch) && dist(ch) <= 1).collect();
    near.sort_unstable();
    queue.extend(near);
    gen.baker.schedule(&queue, &mut gen.pending);
}

/// Collect finished bakes, a few a frame: upload their textures and build their full
/// meshes (`update_lod` redraws their chunks, whose keys change).
fn poll_generated(lod: &mut LodState, models: &mut ModelCtx) {
    let Some(gen) = lod.gen.as_mut() else { return };
    let done: Vec<_> = std::iter::from_fn(|| gen.baker.try_recv()).take(BAKES_PER_FRAME).collect();
    for (chunk, _) in &done {
        gen.pending.remove(chunk);
    }
    let bc = models.formats.as_deref().is_none_or(|f| f.0.contains(CompressedImageFormats::BC));
    for (chunk, result) in done {
        let baked = match result {
            Ok(Some(b)) => b,
            Ok(None) => {
                gen.skip.insert(chunk);
                continue;
            }
            Err(e) => {
                warn!("generated LOD x{} y{}: {e}", chunk.0, chunk.1);
                gen.skip.insert(chunk);
                continue;
            }
        };
        let image = |bytes: &[u8], srgb: bool| {
            dds_image(bytes, srgb, bc).map(|mut img| {
                // One image per chunk: clamp so its edges do not bleed from the far side.
                img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
                    address_mode_u: ImageAddressMode::ClampToEdge,
                    address_mode_v: ImageAddressMode::ClampToEdge,
                    mag_filter: ImageFilterMode::Linear,
                    min_filter: ImageFilterMode::Linear,
                    mipmap_filter: ImageFilterMode::Linear,
                    anisotropy_clamp: 8,
                    ..ImageSamplerDescriptor::linear()
                });
                img.texture_descriptor.label = Some("generated lod");
                img
            })
        };
        let (Ok(d), Ok(n)) = (image(&baked.diffuse, true), image(&baked.normals, false)) else {
            warn!("generated LOD x{} y{}: cannot upload its textures", chunk.0, chunk.1);
            gen.skip.insert(chunk);
            continue;
        };
        let mut terrain_mat = nif_material(StandardMaterial {
            base_color_texture: Some(models.images.add(d)),
            normal_map_texture: Some(models.images.add(n)),
            // As the loaded terrain's materials (terrain.rs).
            perceptual_roughness: LOD_TERRAIN_ROUGHNESS,
            reflectance: LOD_TERRAIN_REFLECTANCE,
            ..default()
        });
        // The mark is read under Physical lighting only (see `apply_lod_terrain_surface`).
        terrain_mat.extension.lod_terrain = nvf_assets::authored::physical_pbr();
        let material = models.materials.add(terrain_mat);
        let hs: Vec<Option<&[f32]>> = baked.heights.iter().map(|h| h.as_deref()).collect();
        let full = lodgen::chunk_mesh(&hs, &[true; 16], gen.job.params.step).map(|m| models.meshes.add(m));
        if baked.baked {
            gen.baked += 1;
        } else {
            gen.cached += 1;
        }
        gen.ready.insert(chunk, GenChunk { heights: baked.heights, material, full });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(lo: Grid, hi: Grid) -> HashSet<Grid> {
        (lo.0..=hi.0).flat_map(|x| (lo.1..=hi.1).map(move |y| (x, y))).collect()
    }

    #[test]
    fn blocks_keep_a_share_of_the_frame_when_terrain_spent_the_budget() {
        // The first block of a frame goes through whatever terrain took (#1058).
        assert!(!block_waits(0, 0.0, 9.0, 4.0));
        // Terrain took everything: blocks go on until their own share is used (#10534).
        assert!(!block_waits(1, 0.1, 6.0, 4.0));
        assert!(!block_waits(12, 0.9, 6.0, 4.0));
        assert!(block_waits(13, 1.0, 6.0, 4.0));
        // Terrain took little: blocks have what is left of the whole budget.
        assert!(!block_waits(40, 3.0, 3.9, 4.0));
        assert!(block_waits(40, 3.0, 4.0, 4.0));
        // A smaller budget (stream_pace.rs, above 60 fps) makes the share smaller too.
        assert!(block_waits(2, 0.25, 1.0, 1.0));
    }

    #[test]
    fn inside_test() {
        let full = square((-2, -2), (2, 2));
        assert!(inside(Vec3::new(0.0, 0.0, 0.0), &full));
        assert!(inside(Vec3::new(3.0 * CELL_SIZE - 1.0, -2.0 * CELL_SIZE + 1.0, 0.0), &full));
        assert!(!inside(Vec3::new(3.0 * CELL_SIZE + 1.0, 0.0, 0.0), &full));
        // The outer edge is outside, inner edges between loaded cells inside.
        assert!(!inside(Vec3::new(3.0 * CELL_SIZE, 0.0, 0.0), &full));
        assert!(inside(Vec3::new(CELL_SIZE, CELL_SIZE, 0.0), &full));
        // A cell of the square still loading is not cut out, nor its edges.
        let mut partial = full.clone();
        partial.remove(&(2, 0));
        assert!(!inside(Vec3::new(2.5 * CELL_SIZE, 0.5 * CELL_SIZE, 0.0), &partial));
        assert!(!inside(Vec3::new(2.0 * CELL_SIZE, 0.5 * CELL_SIZE, 0.0), &partial));
    }

    #[test]
    fn chunk_cells() {
        assert_eq!(chunk_bit((5, -1), (0, 0)), ((4, -4), 1 << (3 * 4 + 1)));
        // Freeside's grid starts at (-10, -8): cell (-3, -6) is in square (-6, -8).
        assert_eq!(chunk_bit((-3, -6), (-10, -8)), ((-6, -8), 1 << (2 * 4 + 3)));
        assert_eq!(chunk_cell((4, -4), 13), (5, -1));
        assert!(in_chunk((5, -1), (4, 4, -4)));
        assert!(in_chunk((-32, 31), (32, -32, 0)));
        assert!(!in_chunk((0, 31), (32, -32, 0)));
    }

    #[test]
    fn distance_to_squares() {
        let p = Vec2::new(100.0, 200.0);
        assert_eq!(square_distance(p, (0, 0), 1), 0.0);
        assert_eq!(square_distance(p, (1, 0), 1), CELL_SIZE - 100.0);
        assert_eq!(square_distance(p, (-2, 0), 1), CELL_SIZE + 100.0);
        let d = square_distance(p, (1, 1), 4);
        assert!((d - ((CELL_SIZE - 100.0).powi(2) + (CELL_SIZE - 200.0).powi(2)).sqrt()).abs() < 1e-2);
    }

    #[test]
    fn chunks_overlap_by_cells() {
        // A level-8 chunk holds the four level-4 chunks of its area, and touches no other.
        assert!(chunks_overlap((8, 0, 0), (4, 4, 4)));
        assert!(chunks_overlap((4, 4, 4), (8, 0, 0)));
        assert!(!chunks_overlap((8, 0, 0), (4, 8, 0)));
        assert!(!chunks_overlap((4, -4, 0), (4, 0, 0)));
        assert!(chunks_overlap((32, -32, -32), (4, -4, -4)));
    }

    /// The chosen chunks tile the ground without overlaps, use level 4 within `near` and
    /// reach no farther than the terrain's reach (250,000 at the defaults, past the object
    /// blocks' 125,000). Levels 4, 8 and 16 appear everywhere: each level's band of
    /// distances (50,000..98,304 for 8, 98,304..196,608 for 16) is wider than its chunk
    /// side (32,768, 65,536), so the chunks in the camera's own row hit it.
    #[test]
    fn chunk_choice() {
        let s = LodSettings::default();
        let reach = s.terrain_reach();
        assert_eq!(reach, 250_000.0);
        for p in [Vec2::new(-69_500.0, 2_500.0), Vec2::new(0.0, 0.0), Vec2::new(55_500.0, 37_536.0), Vec2::new(-1.0, -1.0)] {
            let chosen = select_chunks(p, &s, (0, 0));
            let mut cells: HashMap<Grid, Chunk> = HashMap::new();
            for &ch in &chosen {
                let (l, x, y) = ch;
                assert!(LEVELS.contains(&l));
                assert_eq!((x.rem_euclid(l), y.rem_euclid(l)), (0, 0), "{ch:?} aligned");
                assert!(square_distance(p, (x, y), l) < reach);
                for cx in x..x + l {
                    for cy in y..y + l {
                        assert!(cells.insert((cx, cy), ch).is_none(), "cell ({cx}, {cy}) twice");
                    }
                }
            }
            // Every cell nearer than the reach is covered; those nearer than `near` at level 4.
            let r = (reach / CELL_SIZE) as i32 + 2;
            let (cx, cy) = cell_of(p.x, p.y);
            for x in cx - r..=cx + r {
                for y in cy - r..=cy + r {
                    let d = square_distance(p, (x, y), 1);
                    if d < s.near {
                        assert_eq!(cells.get(&(x, y)).map(|c| c.0), Some(4), "cell ({x}, {y}) at {d}");
                    }
                    // Up to rounding at the chunk scale: a cell inside the reach lies in a
                    // chunk whose nearest point is no farther.
                    if d < reach {
                        assert!(cells.contains_key(&(x, y)), "cell ({x}, {y}) at {d} not covered");
                    }
                }
            }
            for l in [4, 8, 16] {
                assert!(chosen.iter().any(|c| c.0 == l), "level {l} at {p}");
            }
            // Terrain is drawn past the object blocks' `far`.
            assert!(chosen.iter().any(|&(l, x, y)| square_distance(p, (x, y), l) >= s.far), "nothing beyond far at {p}");
            // Level 32 beyond its split distance when the reach goes far enough past it.
            assert!(select_chunks(p, &LodSettings { far: 400_000.0, ..s }, (0, 0)).iter().any(|c| c.0 == 32));
        }
        // Coarser chunks stay outside their split distance.
        let p = Vec2::new(0.0, 0.0);
        for (l, x, y) in select_chunks(p, &s, (0, 0)) {
            let d = square_distance(p, (x, y), l);
            assert!(l == 4 || d >= s.near.max(s.split * l as f32 * CELL_SIZE), "({l}, {x}, {y}) at {d}");
        }
        assert!(select_chunks(p, &LodSettings { far: 0.0, terrain_far: 0.0, ..s }, (0, 0)).is_empty());
    }

    /// From the hill above Goodsprings where the original was captured (#3055), on
    /// WastelandNV's grid (origin -64, -64): level-32 chunks appear. The level-32 columns
    /// lie at x distances 0, 65,725 and 196,797 to the west and 65,347 and 196,419 to the
    /// east, the rows at 0 (its own), 5,770 south and 125,302 north. So (32, -96, 0) is
    /// 196,797 away (past level 32's split distance 1.5 × 32 × 4,096 = 196,608, inside
    /// 250,000) and (32, 32, 32) √(196,419² + 125,302²) ≈ 232,983.
    #[test]
    fn level_32_from_the_goodsprings_hill() {
        let s = LodSettings::default();
        let p = Vec2::new(-65_347.0, 5_770.0);
        let chosen = select_chunks(p, &s, (-64, -64));
        assert!(chosen.contains(&(32, -96, 0)), "{chosen:?}");
        assert!(chosen.contains(&(32, 32, 32)), "{chosen:?}");
        let d = square_distance(p, (32, 32), 32);
        assert!((d - 232_983.0).abs() < 10.0, "{d}");
        // With the old single reach (the terrain stopping at `far`) neither is drawn.
        let old = select_chunks(p, &LodSettings { terrain_far: 0.0, ..s }, (-64, -64));
        assert!(!old.iter().any(|c| c.0 == 32));
        assert!(old.iter().all(|&(l, x, y)| square_distance(p, (x, y), l) < s.far));
    }

    /// The terrain's reach is `terrain_far`, or `far` when that is larger; a larger `far`
    /// draws terrain past 250,000.
    #[test]
    fn terrain_reach_follows_a_larger_far() {
        let s = LodSettings::default();
        assert_eq!(LodSettings { far: 300_000.0, ..s }.terrain_reach(), 300_000.0);
        assert_eq!(LodSettings { terrain_far: 100_000.0, ..s }.terrain_reach(), 125_000.0);
        assert_eq!(LodSettings { far: 0.0, ..s }.terrain_reach(), 250_000.0);
        // From (0, 0) the level-32 chunk two columns east is 262,144 away: beyond the
        // default reach, inside a `far` of 300,000.
        let p = Vec2::new(0.0, 0.0);
        assert_eq!(square_distance(p, (64, 0), 32), 262_144.0);
        assert!(!select_chunks(p, &s, (0, 0)).iter().any(|&(_, x, y)| x >= 64 || y >= 64));
        assert!(select_chunks(p, &LodSettings { far: 300_000.0, ..s }, (0, 0)).contains(&(32, 64, 0)));
        // Object blocks gone (`far` 0), the terrain stays.
        assert!(!select_chunks(p, &LodSettings { far: 0.0, ..s }, (0, 0)).is_empty());
        assert!(block_squares(p, &LodSettings { far: 0.0, ..s }, (0, 0)).is_empty());
    }

    /// Object blocks stop at `far` (125,000) though the terrain reaches 250,000: exactly
    /// the level-4 squares nearer than `far` are listed, nearest first.
    #[test]
    fn block_squares_stop_at_far() {
        let s = LodSettings::default();
        let o = (-64, -64);
        for p in [Vec2::new(-65_347.0, 5_770.0), Vec2::new(0.0, 0.0), Vec2::new(-1.0, -1.0)] {
            let squares = block_squares(p, &s, o);
            assert!(!squares.is_empty());
            let ds: Vec<f32> = squares.iter().map(|&sq| square_distance(p, sq, LEVEL)).collect();
            assert!(ds.windows(2).all(|w| w[0] <= w[1]), "nearest first at {p}");
            let set: HashSet<Grid> = squares.iter().copied().collect();
            assert_eq!(set.len(), squares.len());
            let (cx, cy) = cell_of(p.x, p.y);
            // 40 cells = 163,840 units: past `far` plus a square's side.
            for x in (align(cx - 40, o.0, LEVEL)..=cx + 40).step_by(LEVEL as usize) {
                for y in (align(cy - 40, o.1, LEVEL)..=cy + 40).step_by(LEVEL as usize) {
                    let d = square_distance(p, (x, y), LEVEL);
                    assert_eq!(set.contains(&(x, y)), d < s.far, "square ({x}, {y}) at {d}");
                }
            }
        }
        assert_eq!((squares_within(250_000.0), squares_within(125_000.0), squares_within(0.0), squares_within(-1.0)), (16, 8, 0, 0));
    }

    #[test]
    fn chunks_follow_the_worlds_lod_origin() {
        // Freeside: south-west cell (-10, -8) [observed: freesideworld.dlodsettings,
        // whose files are level4.x-10 … x6, y-8 … y12].
        let b = [4, 0, 0, 0, 8, 0, 0, 0, 32, 0, 0, 0, 0xF6, 0xFF, 0xF8, 0xFF, 7, 0, 12, 0, 4, 0, 0, 0];
        assert_eq!(settings_origin(&b), Some((-10, -8)));
        assert_eq!(settings_origin(&b[..13]), None);
        let s = LodSettings::default();
        let o = (-10, -8);
        let chosen = select_chunks(Vec2::new(-6500.0, -10500.0), &s, o);
        assert!(!chosen.is_empty());
        for &(l, x, y) in &chosen {
            assert_eq!(((x - o.0).rem_euclid(l), (y - o.1).rem_euclid(l)), (0, 0), "({l}, {x}, {y}) off the grid");
        }
        assert!(chosen.contains(&(4, -2, -4)), "the camera's own square, freesideworld.level4.x-2.y-4");
        assert_eq!((align(-3, -10, 4), align(-6, -8, 4)), (-6, -8));
        assert_eq!((align(-11, -10, 4), align(0, 0, 32)), (-14, 0));
        assert_eq!(block_path("freesideworld", -2, -4), "meshes\\landscape\\lod\\freesideworld\\blocks\\freesideworld.level4.x-2.y-4.nif");
    }

    /// #9322: which files name an object block's square: level 4's plain ones of that world.
    #[test]
    fn block_files_name_their_square() {
        let sq = |p: &str| block_square("testmon", p);
        for (x, y) in [(15, -13), (-2, -4), (0, 0)] {
            assert_eq!(sq(&block_path("testmon", x, y)), Some((x, y)));
        }
        let at = |file: &str| format!("meshes\\landscape\\lod\\testmon\\blocks\\{file}");
        for other in ["testmon.level8.x15.y-13.nif", "testmon.level4.high.x15.y-13.nif", "testmon.level4.x15.y-13.high.nif", "testmon.level4.x015.y-13.nif", "testmon.level4.x15.nif", "testmontop.level4.x15.y-13.nif"] {
            assert_eq!(sq(&at(other)), None, "{other}");
        }
        assert_eq!(sq(&block_path("testmontop", 15, -13)), None, "a world whose name only starts the same");
        assert_eq!(sq("meshes\\landscape\\lod\\testmon\\testmon.level4.x15.y-13.nif"), None, "a terrain chunk");
    }

    /// #9322: a set of blocks on another grid than its settings file's gives the grid; one
    /// with any block on the settings file's, Freeside's (#1533) too, and one with no block
    /// keep the settings file's.
    #[test]
    fn the_block_files_give_the_grid_only_where_the_settings_file_finds_none() {
        let grid = |x0: i32, y0: i32| (0..6).flat_map(move |i| (0..8).map(move |j| (x0 + i * LEVEL, y0 + j * LEVEL)));
        // The report's: settings (4, -25), blocks at x 11 … 31, y -25 … 3.
        let o = blocks_origin((4, -25), grid(11, -25));
        assert_eq!(o, (11, -25));
        // From the report's place every block file in reach is asked for, each square once.
        let squares = block_squares(Vec2::new(63_597.0, -38_950.0), &LodSettings::default(), o);
        assert!(grid(11, -25).all(|sq| squares.contains(&sq)), "all of its files are found");
        let before = block_squares(Vec2::new(63_597.0, -38_950.0), &LodSettings::default(), (4, -25));
        assert!(!grid(11, -25).any(|sq| before.contains(&sq)), "the settings file's grid finds none");
        // Matching sets: nothing changes, wherever their own south-west file is.
        assert_eq!(blocks_origin((-64, -64), grid(-40, -20)), (-64, -64));
        assert_eq!(blocks_origin((-10, -8), grid(-10, -8)), (-10, -8), "Freeside");
        assert_eq!(blocks_origin((-10, -8), grid(-6, 0)), (-10, -8), "Freeside, not from its corner");
        // One axis alone off is off; one block on the settings file's grid keeps it.
        assert_eq!(blocks_origin((0, 0), grid(0, 1)), (0, 1));
        assert_eq!(blocks_origin((4, -25), grid(11, -25).chain([(8, -21)])), (4, -25));
        assert_eq!(blocks_origin((4, -25), std::iter::empty()), (4, -25), "no block at all");
        // Two foreign grids: the one with more files; as many: always the same one.
        assert_eq!(blocks_origin((0, 0), grid(1, 1).chain([(2, 2)])), (1, 1));
        assert_eq!(blocks_origin((0, 0), [(6, 2), (5, 1)].into_iter()), (5, 1));
        assert_eq!(blocks_origin((0, 0), [(5, 1), (6, 2)].into_iter()), (5, 1));
    }

    /// #9322 through mounted files: the settings file's grid for the terrain, the block
    /// files' for the blocks; a set that matches, one without blocks and one without a
    /// settings file.
    #[test]
    fn the_grids_are_read_from_the_mounted_files() {
        let dir = std::env::temp_dir().join(format!("nvf-lod-grids-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let put = |path: String, bytes: &[u8]| {
            let to = dir.join(path.replace('\\', "/"));
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::write(to, bytes).unwrap();
        };
        let settings = |x: i16, y: i16| {
            let mut b = vec![0u8; 24];
            b[12..14].copy_from_slice(&x.to_le_bytes());
            b[14..16].copy_from_slice(&y.to_le_bytes());
            b
        };
        for (name, at) in [("offgrid", (4, -25)), ("ongrid", (-10, -8)), ("noblocks", (4, -25))] {
            put(format!("lodsettings\\{name}.dlodsettings"), &settings(at.0, at.1));
        }
        for (name, x, y) in [("offgrid", 15, -13), ("offgrid", 11, -9), ("ongrid", -2, -4), ("ongrid", 2, 0), ("nosettings", 7, 6)] {
            put(block_path(name, x, y), b"");
        }
        let vfs = fnv_vfs::Vfs::open(&dir, &[]).unwrap();
        let game = nvf_assets::GameData::new(Arc::new(vfs), Arc::new(fnv_nif::Schema::default()));
        let grids = |name: &str| named_lod_grids(&game, name);
        assert_eq!(grids("offgrid"), LodGrids { terrain: (4, -25), blocks: (11, -13) });
        assert_eq!(grids("ongrid"), LodGrids { terrain: (-10, -8), blocks: (-10, -8) });
        assert_eq!(grids("noblocks"), LodGrids { terrain: (4, -25), blocks: (4, -25) });
        assert_eq!(grids("nosettings"), LodGrids { terrain: (0, 0), blocks: (7, 6) });
        assert_eq!(grids("nothing"), LodGrids::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn split_by_cell_parts() {
        // Two triangles in cell (0, 0) sharing vertices, one in cell (2, 1) of chunk (0, 0).
        let s = CELL_SIZE;
        let mut m = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
        let pos = vec![
            [1.0, 1.0, 0.0],
            [9.0, 1.0, 0.0],
            [9.0, 9.0, 0.0],
            [1.0, 9.0, 0.0],
            [2.2 * s, 1.2 * s, 0.0],
            [2.4 * s, 1.2 * s, 0.0],
            [2.3 * s, 1.4 * s, 0.0],
        ];
        m.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
        m.insert_attribute(Mesh::ATTRIBUTE_UV_0, (0..7).map(|i| [i as f32, 0.0]).collect::<Vec<[f32; 2]>>());
        m.insert_indices(Indices::U16(vec![0, 1, 2, 0, 2, 3, 4, 5, 6]));
        let parts = split_by_cell(&m, &Affine3A::IDENTITY, (0, 0));
        assert_eq!(parts.len(), CELLS);
        assert_eq!(parts.iter().filter(|p| p.is_some()).count(), 2);
        let a = parts[0].as_ref().unwrap();
        assert_eq!(a.count_vertices(), 4);
        assert_eq!(a.indices().unwrap().len(), 6);
        let b = parts[LEVEL as usize + 2].as_ref().unwrap();
        assert_eq!(b.count_vertices(), 3);
        let Some(VertexAttributeValues::Float32x2(uv)) = b.attribute(Mesh::ATTRIBUTE_UV_0) else { panic!() };
        assert_eq!(uv, &vec![[4.0, 0.0], [5.0, 0.0], [6.0, 0.0]]);
    }

    /// #3014: a block's mask sets the cells of its non-empty segments (segment i is cell
    /// (i / 4, i mod 4), x-major); a shape without segments, or with too many, holds every
    /// cell; no shape holds nothing; shapes add up. The contents answer per cell.
    #[test]
    fn block_contents_from_segments() {
        let segments = [0..0, 0..2, 2..2, 2..2, 2..2, 2..2, 2..3];
        assert_eq!(segment_mask([&segments[..]]), (1 << segment_cell(1)) | (1 << segment_cell(6)));
        assert_eq!(segment_mask([&segments[..]]), (1 << 4) | (1 << 9), "cells (0, 1) and (1, 2)");
        assert_eq!(segment_mask(std::iter::empty::<&[std::ops::Range<usize>]>()), 0, "a block with no shape");
        assert_eq!(segment_mask([&[][..]]), u16::MAX, "a shape without segments: every cell");
        assert_eq!(segment_mask([&vec![0..1; CELLS + 1][..]]), u16::MAX, "too many segments");
        let other = 0..1;
        assert_eq!(segment_mask([&segments[..], std::slice::from_ref(&other)]), (1 << 4) | (1 << 9) | 1, "two shapes");
        let mut c = BlockContents::default();
        c.follow("wastelandnv", (-64, -64));
        assert_eq!(c.segment((-20, 1)), None, "unknown until its block is prepared");
        // Square (-20, 0) on the grid from (-64, -64); cell (-20, 1) is its bit 4.
        c.set((-20, 0), 1 << 4);
        assert_eq!(c.segment((-20, 1)), Some(true));
        assert_eq!(c.segment((-19, 1)), Some(false), "an empty segment");
        assert_eq!(c.segment((-17, 3)), Some(false), "same square");
        assert_eq!(c.segment((-16, 0)), None, "the next square");
        c.follow("wastelandnv", (-64, -64));
        assert_eq!(c.known(), 1, "the same files: kept");
        c.follow("freeside", (-10, -8));
        assert_eq!((c.known(), c.segment((-20, 1))), (0, None), "another worldspace's files: forgotten");
    }

    #[test]
    fn split_by_segment_keeps_objects_whole() {
        // An object of two triangles in segment 1 (cell (0, 1)) whose second triangle lies
        // in cell (1, 1), and a triangle in segment 6 (cell (1, 2)); segment 0 is empty.
        let s = CELL_SIZE;
        let mut m = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
        let pos = vec![
            [0.5 * s, 1.5 * s, 0.0],
            [0.9 * s, 1.5 * s, 0.0],
            [0.9 * s, 1.9 * s, 0.0],
            [1.4 * s, 1.5 * s, 0.0],
            [1.2 * s, 2.2 * s, 0.0],
            [1.4 * s, 2.2 * s, 0.0],
            [1.3 * s, 2.4 * s, 0.0],
        ];
        m.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
        m.insert_indices(Indices::U32(vec![0, 1, 2, 1, 3, 2, 4, 5, 6]));
        let segments = [0..0, 0..2, 2..2, 2..2, 2..2, 2..2, 2..3];
        let parts = split_by_segment(&m, &segments).unwrap();
        assert_eq!(parts.len(), CELLS);
        assert_eq!(parts.iter().filter(|p| p.is_some()).count(), 2);
        // Cell (0, 1) is bit 1 * 4 + 0, cell (1, 2) bit 2 * 4 + 1 (`chunk_bit`).
        assert_eq!((segment_cell(1), segment_cell(6)), (4, 9));
        assert_eq!(chunk_bit((0, 1), (0, 0)).1, 1 << segment_cell(1));
        let object = parts[4].as_ref().unwrap();
        assert_eq!((object.count_vertices(), object.indices().unwrap().len()), (4, 6));
        assert_eq!(parts[9].as_ref().unwrap().count_vertices(), 3);
        // By triangle centre the object is cut in two.
        let cut = split_by_cell(&m, &Affine3A::IDENTITY, (0, 0));
        assert_eq!(cut[4].as_ref().unwrap().indices().unwrap().len(), 3);
        assert!(cut[5].is_some());
        // No segments, too many, or ranges past the mesh: not split this way.
        assert!(split_by_segment(&m, &[]).is_none());
        assert!(split_by_segment(&m, &vec![0..0; CELLS + 1]).is_none());
        assert!(split_by_segment(&m, std::slice::from_ref(&(0..4))).is_none());
    }

    fn quad(uv: bool) -> Mesh {
        let s = CELL_SIZE;
        let mut m = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
        m.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[1.0, 1.0, 9.0], [s - 1.0, 1.0, 9.0], [s - 1.0, s - 1.0, 9.0], [1.0, s - 1.0, 9.0], [2.0 * s, 1.0, 9.0]]);
        if uv {
            m.insert_attribute(Mesh::ATTRIBUTE_UV_0, (0..5).map(|i| [i as f32, 0.5]).collect::<Vec<[f32; 2]>>());
        }
        m.insert_indices(Indices::U32(vec![0, 1, 2, 0, 2, 3, 1, 4, 2]));
        m
    }

    #[test]
    fn terrain_mesh_shading_and_trim() {
        assert!(terrain_mesh(&quad(false), None, 0.0).is_none(), "untextured shape is skipped");
        let m = terrain_mesh(&quad(true), None, 0.0).unwrap();
        let Some(VertexAttributeValues::Float32x3(n)) = m.attribute(Mesh::ATTRIBUTE_NORMAL) else { panic!() };
        assert!(n.iter().all(|v| *v == [0.0, 0.0, 1.0]));
        let Some(VertexAttributeValues::Float32x4(t)) = m.attribute(Mesh::ATTRIBUTE_TANGENT) else { panic!() };
        assert!(t.iter().all(|v| *v == [1.0, 0.0, 0.0, 1.0]));
        // Loaded cell (0, 0): the two triangles inside go, the one reaching east stays.
        let id = Affine3A::IDENTITY;
        let m = terrain_mesh(&quad(true), Some((&id, &square((0, 0), (0, 0)))), 0.0).unwrap();
        assert_eq!(m.indices().unwrap().len(), 3);
    }

    #[test]
    fn diffuse_states_from_the_material() {
        let mut images = Assets::<Image>::default();
        let loaded = images.add(Image::default());
        let on_its_way = images.reserve_handle();
        let with = |t: Option<Handle<Image>>| nif_material(StandardMaterial { base_color_texture: t, ..default() });
        assert_eq!(diffuse_of(Some(&with(Some(loaded))), &images), Diffuse::Ready);
        assert_eq!(diffuse_of(Some(&with(Some(on_its_way))), &images), Diffuse::Loading);
        assert_eq!(diffuse_of(Some(&with(None)), &images), Diffuse::Missing, "the white fallback");
        assert_eq!(diffuse_of(None, &images), Diffuse::Loading, "material not in the store yet");
    }

    /// A shape for [`surface`]: its diffuse, and whether the loaded cells cut it all out.
    type Fake = (Diffuse, bool);

    fn surface_of(shapes: &[Fake]) -> Surface {
        surface(shapes, |s: &Fake| s.0, |s: &Fake| s.1)
    }

    #[test]
    fn surface_of_a_chunk() {
        use Diffuse::*;
        assert_eq!(surface_of(&[(Ready, false), (Ready, false)]), Surface::Ready);
        assert_eq!(surface_of(&[(Ready, false), (Loading, false)]), Surface::Pending);
        assert_eq!(surface_of(&[(Loading, false), (Missing, false)]), Surface::Pending, "waits for what is on its way first");
        assert!(matches!(surface_of(&[(Missing, false), (Ready, false)]), Surface::Failed(_)));
        // Nothing textured to draw: empty, not failed.
        assert_eq!(surface_of(&[]), Surface::Empty);
        // Fully trimmed by the loaded cells: empty whatever its diffuse, never failed.
        assert_eq!(surface_of(&[(Missing, true), (Loading, true)]), Surface::Empty);
        // Partly trimmed: the cut shape no longer matters, the drawn one does.
        assert_eq!(surface_of(&[(Missing, true), (Ready, false)]), Surface::Ready);
        assert!(matches!(surface_of(&[(Missing, false), (Ready, true)]), Surface::Failed(_)));
    }

    #[test]
    fn chunk_surface_reads_the_prepared_shapes() {
        let mut images = Assets::<Image>::default();
        let mut materials = Assets::<NifMaterial>::default();
        let mat = |materials: &mut Assets<NifMaterial>, t: Option<Handle<Image>>| materials.add(nif_material(StandardMaterial { base_color_texture: t, ..default() }));
        let shape = |m: Mesh, material: Handle<NifMaterial>| PreparedShape {
            mesh: Handle::default(),
            material,
            transform: Affine3A::IDENTITY,
            name: None,
            ancestors: Vec::new(),
            node: None,
            own: Affine3A::IDENTITY,
            cpu: Some(Arc::new(m)),
            segments: Vec::new(),
            external_emittance: false,
            look: nvf_assets::material_anim::Look::stored([0.0; 3], 1.0, 1.0),
            missing_diffuse: None,
            block: 0,
            skin: None,
            hidden_at_rest: false,
        };
        let white = mat(&mut materials, None);
        let textured = mat(&mut materials, Some(images.add(Image::default())));
        let loading = mat(&mut materials, Some(images.reserve_handle()));
        // The untextured water shape (no UVs) is never drawn, so its lack of a diffuse
        // does not count.
        let model = PreparedModel { shapes: vec![shape(quad(true), textured.clone()), shape(quad(false), white.clone())], ..default() };
        assert_eq!(chunk_surface(&model, &materials, &images, None), Surface::Ready);
        let model = PreparedModel { shapes: vec![shape(quad(true), loading)], ..default() };
        assert_eq!(chunk_surface(&model, &materials, &images, None), Surface::Pending);
        let model = PreparedModel { shapes: vec![shape(quad(true), white.clone())], ..default() };
        assert!(matches!(chunk_surface(&model, &materials, &images, None), Surface::Failed(_)));
        // Cell (0, 0) loaded: the quad's east triangle still draws.
        let cell = square((0, 0), (0, 0));
        assert!(matches!(chunk_surface(&model, &materials, &images, Some(&cell)), Surface::Failed(_)));
        // Cells (0, 0) to (2, 0) loaded: every triangle is cut out, nothing is drawn.
        let cells = square((0, 0), (2, 0));
        assert_eq!(chunk_surface(&model, &materials, &images, Some(&cells)), Surface::Empty);
    }

    /// The camera comes closer: a level-16 chunk gives way to four level-8 quarters. One
    /// whose diffuse is on its way is not spawned, so the level-16 chunk stays drawn (no
    /// untextured quarter, no hole); one whose diffuse failed is spawned (with the fallback
    /// colour) and counts as covering, as a ready one does (#3096).
    #[test]
    fn loading_keeps_the_outgoing_chunk_failed_covers() {
        use Diffuse::*;
        let coarse: Chunk = (16, 0, 0);
        let quarters = [(8, 0, 0), (8, 8, 0), (8, 0, 8), (8, 8, 8)];
        let spawn_with = |of: &dyn Fn(Chunk) -> Surface| -> HashSet<Chunk> { quarters.iter().copied().filter(|&q| admit(&of(q))).collect() };
        let ready = |_: Chunk| surface_of(&[(Ready, false)]);
        let one_loading = |q: Chunk| if q == quarters[1] { surface_of(&[(Loading, false)]) } else { ready(q) };
        let spawned = spawn_with(&one_loading);
        assert!(!spawned.contains(&quarters[1]), "not spawned while its diffuse loads");
        assert!(!covered(coarse, &quarters, |c| spawned.contains(c)), "the outgoing chunk stays drawn");
        let one_failed = |q: Chunk| if q == quarters[1] { surface_of(&[(Missing, false)]) } else { ready(q) };
        let spawned = spawn_with(&one_failed);
        assert!(spawned.contains(&quarters[1]), "a failed diffuse is drawn (fallback colour)");
        assert!(covered(coarse, &quarters, |c| spawned.contains(c)), "and covers like a ready one");
        let one_trimmed = |q: Chunk| if q == quarters[1] { surface_of(&[(Missing, true)]) } else { ready(q) };
        assert_eq!(one_trimmed(quarters[1]), Surface::Empty);
        assert!(covered(coarse, &quarters, |c| spawn_with(&one_trimmed).contains(c)));
    }

    #[test]
    fn fallback_colour_is_not_white() {
        let mut images = Assets::<Image>::default();
        let normal = images.add(Image::default());
        let m = nif_material(StandardMaterial { base_color_texture: None, normal_map_texture: Some(normal.clone()), ..default() });
        let f = fallback_material(&m);
        assert!(f.base.base_color_texture.is_none());
        assert_ne!(f.base.base_color, Color::WHITE, "never Bevy's white");
        let c = f.base.base_color.to_srgba();
        let [r, g, b] = lodgen::NO_BASE_SRGB;
        assert!((c.red - r).abs() < 1e-6 && (c.green - g).abs() < 1e-6 && (c.blue - b).abs() < 1e-6, "the generated LOD's missing-base colour");
        assert_eq!(f.base.normal_map_texture, Some(normal), "the normal map still shades it");
        assert_eq!(f.base.depth_bias, m.base.depth_bias);
    }

    #[test]
    fn texture_failure_names_the_shapes_own_texture() {
        let failures = vec![
            "textures\\landscape\\lod\\wastelandnv\\normals\\wastelandnv.n.level8.x-16.y0.dds: bad".to_string(),
            "textures\\landscape\\lod\\wastelandnv\\diffuse\\wastelandnv.n.level8.x-16.y0.dds: not in any archive".to_string(),
        ];
        let f = texture_failure(&failures, "textures\\landscape\\lod\\wastelandnv\\diffuse\\wastelandnv.n.level8.x-16.y0.dds");
        assert!(f.ends_with("diffuse\\wastelandnv.n.level8.x-16.y0.dds: not in any archive"), "{f}");
        // A path the cache reported nothing for is still named.
        assert_eq!(texture_failure(&failures, "textures\\a.dds"), "textures\\a.dds: not loaded");
    }

    /// Each spawned shape gets its own fallback copy, owned by its handle alone: despawning
    /// the entity drops the last handle and releases the copy; the source material is not
    /// held by it, so it can be evicted as before.
    #[test]
    fn fallback_copy_is_owned_by_the_entity() {
        let mut materials = Assets::<NifMaterial>::default();
        let src = materials.add(nif_material(StandardMaterial::default()));
        let a = fallback_for(&mut materials, &src).unwrap();
        let b = fallback_for(&mut materials, &src).unwrap();
        assert_ne!(a.id(), b.id(), "no shared cache entry");
        for h in [&a, &b, &src] {
            let Handle::Strong(arc) = h else { panic!("strong handle") };
            assert_eq!(Arc::strong_count(arc), 1, "only the entity's handle holds it");
        }
        assert!(materials.get(&a).is_some_and(|m| m.base.base_color_texture.is_none() && m.base.base_color != Color::WHITE));
        assert!(describe_base(&materials.get(&a).unwrap().base).starts_with("base colour sRGB 0.45 0.42 0.38, no base texture"));
        assert!(fallback_for(&mut materials, &Handle::default()).is_none(), "no source material: none");
    }

    #[test]
    fn skirts_hang_from_open_edges() {
        // The three triangles have 5 open edges (two shared: 0-2 and 1-2).
        let m = terrain_mesh(&quad(true), None, 300.0).unwrap();
        assert_eq!(m.count_vertices(), 5 + 2 * 5);
        assert_eq!(m.indices().unwrap().len(), 9 + 6 * 5);
        let Some(VertexAttributeValues::Float32x3(p)) = m.attribute(Mesh::ATTRIBUTE_POSITION) else { panic!() };
        assert!(p[5..].iter().all(|v| v[2] == 9.0 - 300.0));
        // Hanging vertices keep their edge vertex's UV.
        let Some(VertexAttributeValues::Float32x2(uv)) = m.attribute(Mesh::ATTRIBUTE_UV_0) else { panic!() };
        assert_eq!(uv.len(), p.len());
        for (k, v) in p.iter().enumerate().skip(5) {
            let src = (0..5).find(|&i| p[i][0] == v[0] && p[i][1] == v[1]).unwrap();
            assert_eq!(uv[k], uv[src]);
        }
        // Every skirt triangle faces outwards: away from the mesh's centre.
        let idx: Vec<u32> = match m.indices().unwrap() {
            Indices::U32(i) => i.clone(),
            Indices::U16(_) => unreachable!(),
        };
        let centre = Vec3::new(CELL_SIZE * 0.8, CELL_SIZE * 0.4, 0.0);
        for t in idx[9..].chunks(3) {
            let [a, b, c] = [0, 1, 2].map(|i| Vec3::from_array(p[t[i] as usize]));
            let n = (b - a).cross(c - a);
            let mid = (a + b + c) / 3.0;
            assert!(n.z.abs() < 1e-3, "vertical");
            assert!(n.truncate().dot((mid - centre).truncate()) > 0.0, "outwards {t:?}");
        }
        assert_eq!(skirt_depth(4), 512.0);
    }

    #[test]
    fn lod_terrain_surface_matches_loaded_land_under_physical_only() {
        // Unflagged game LOD terrain chunk under Physical lighting: reflectance 0.32 -> 0.2,
        // roughness 0.86 -> 0.95 (#6158).
        let mut phys = nif_material(StandardMaterial {
            perceptual_roughness: 0.86,
            reflectance: 0.32,
            flip_normal_map_y: true,
            ..default()
        });
        assert!(lod_terrain_material_needs_setup(&phys, true));
        apply_lod_terrain_surface(&mut phys, true);
        assert_eq!(phys.base.depth_bias, -50.0);
        assert!(!phys.base.flip_normal_map_y);
        assert_eq!(phys.base.perceptual_roughness, LOD_TERRAIN_ROUGHNESS);
        assert_eq!(phys.base.reflectance, LOD_TERRAIN_REFLECTANCE);
        assert!(phys.extension.lod_terrain, "marked for the Physical macro/strata breakup (#6176)");
        assert!(!lod_terrain_material_needs_setup(&phys, true));

        // Display-value mode keeps its matte 0.0 reflectance and original roughness.
        let mut disp = nif_material(StandardMaterial {
            perceptual_roughness: 0.72,
            reflectance: 0.0,
            flip_normal_map_y: true,
            ..default()
        });
        apply_lod_terrain_surface(&mut disp, false);
        assert_eq!(disp.base.perceptual_roughness, 0.72);
        assert_eq!(disp.base.reflectance, 0.0);
        // The mark is set under Physical lighting only: it is part of the pipeline key, and
        // only Physical turns it into NVF_TERRAIN_MACRO (nif_material.rs specialize), so a
        // Display chunk keeps the pipeline it had and is not set up again for the mark.
        assert!(!disp.extension.lod_terrain);
        assert!(!lod_terrain_material_needs_setup(&disp, false));

        // Authored PBR or specular-masked materials are left alone.
        let mut authored = nif_material(StandardMaterial {
            perceptual_roughness: 0.60,
            reflectance: 0.5,
            flip_normal_map_y: true,
            ..default()
        });
        authored.extension.emissive_rule.w = 1.0;
        apply_lod_terrain_surface(&mut authored, true);
        assert_eq!(authored.base.perceptual_roughness, 0.60);
        assert_eq!(authored.base.reflectance, 0.5);
        // They are still marked for the macro breakup, and not set up again.
        assert!(authored.extension.lod_terrain);
        assert!(!lod_terrain_material_needs_setup(&authored, true));

        let mut masked = nif_material(StandardMaterial {
            perceptual_roughness: 0.65,
            reflectance: 2.0,
            specular_texture: Some(Handle::default()),
            flip_normal_map_y: true,
            ..default()
        });
        apply_lod_terrain_surface(&mut masked, true);
        assert_eq!(masked.base.perceptual_roughness, 0.65);
        assert_eq!(masked.base.reflectance, 2.0);

        // Unflagged LOD object blocks clamp roughness/reflectance without touching
        // depth_bias or flip_normal_map_y (#6158).
        let mut block = nif_material(StandardMaterial {
            perceptual_roughness: 0.86,
            reflectance: 0.32,
            flip_normal_map_y: true,
            ..default()
        });
        assert!(lod_surface_needs_matte(&block, true));
        assert!(!lod_surface_needs_matte(&block, false));
        apply_lod_matte_surface(&mut block, true);
        assert_eq!(block.base.depth_bias, 0.0);
        assert!(block.base.flip_normal_map_y);
        assert_eq!(block.base.perceptual_roughness, LOD_TERRAIN_ROUGHNESS);
        assert_eq!(block.base.reflectance, LOD_TERRAIN_REFLECTANCE);
        assert!(!lod_surface_needs_matte(&block, true));
    }
}
