//! 4 × 4 near (#2676): the loaded landscape drawn at 4 × 4 near the camera and 2 × 2 further
//! away, on the one 4 × 4 surface the collision uses (`nvf_play::smooth_terrain`, the
//! settings page's Smooth terrain row). [design, #2676; NVForever's own rule, not the
//! original's behaviour; the distances are to be tuned from pictures.]
//!
//! - **Levels**: each loaded quadrant is drawn with every vertex of the 4 × 4 surface
//!   (`QuadrantDraw::FULL`) or every other one (`QuadrantDraw::HALF`, exactly the 2 × 2
//!   surface: `fnv_world::land_surface::QuadrantDraw`).
//! - **Rule** (`nvf_play::smooth_terrain::DistanceRule`): a quadrant becomes 4 × 4 when the
//!   camera comes within `near` units of its square (seen from above; 0 over it) and 2 × 2
//!   again beyond `far` = `near` + 512, keeping its level in between, so one at the
//!   boundary does not flicker. A cell's quadrants are first drawn 2 × 2 (its meshes are
//!   built with it, on the read pool, `first_draw`); new cells load at the edge of the
//!   loaded grid, far from the camera.
//! - **No cracks**: a 4 × 4 quadrant's side next to a 2 × 2 quadrant, or next to a quadrant
//!   not loaded (it loads as 2 × 2), is drawn coarse: its in-between vertices on the 2 × 2
//!   side's straight segments. A level change therefore also redraws the 4 × 4 neighbours
//!   whose sides depend on it.
//! - **Redraws** run as one batch at a time: the quadrants whose wanted drawing differs from
//!   the drawn one are rebuilt on the read pool (`nvf_assets::read_pool`, the workers that
//!   read cells ahead), from what the cell was spawned with (`crate::terrain::TerrainSource`;
//!   no record is read again). When the whole batch is built, its meshes are spawned hidden,
//!   with the visibility range (the cell fade's dither step) their quadrant's old meshes
//!   have, so the right pipeline is chosen when they are first drawn. The old meshes stay
//!   until every new mesh is on the GPU: uploaded and given its buffer slabs, as the render
//!   world says ([`MeshReadiness`]; the shared upload limit can hold meshes back for frames,
//!   world.rs `UPLOAD_BYTES_PER_FRAME`). Then, in one frame, the batch is checked against
//!   the cells loaded now (a quadrant whose sides no longer fit its neighbours' drawing
//!   after the swap, because a cell unloaded or loaded again meanwhile, is left as it was
//!   and its new meshes dropped, until no such quadrant is left) and the rest are shown
//!   while their old meshes are despawned: neighbours that depend on each other change
//!   together. After [`WAIT_CAP_FRAMES`] frames without the GPU's word the batch is given up:
//!   the old meshes stay, the new are dropped, and no redraw is planned for a while (twice
//!   as long after each such batch, at most [`MAX_BACKOFF_FRAMES`]; the first is warned, the
//!   rest counted in the exit summary). Levels are looked at again once a batch is in. Only
//!   cells in the streamer's loaded or spawning lists count; a retired cell (its children
//!   being despawned over frames) is forgotten at once, and its quadrants leave a waiting
//!   batch and its watch. The new meshes' visibility range comes from the cell's fade as
//!   the streamer has it this frame (the system runs after `fade::fade_cells`, its commands
//!   applied), else the old meshes' fully drawn one, so a fade finishing meanwhile does
//!   not leave them on a fade step.
//! - **Collision** stays on the 4 × 4 surface for every loaded cell: actors near the player
//!   stand on what is drawn once their quadrant is redrawn; at a distance the drawn 2 × 2
//!   ground is within about a unit of it (world.md §3 "Smoothing").
//! - **Log**: `terrain levels: first redraw: …` at the first batch, then at most every
//!   [`LOG_EVERY`] seconds while redraws happen `terrain levels: <f> quadrants drawn 4 x 4,
//!   <c> 2 x 2; <b> redraws of <n> quadrants in the last <s> s (build <ms> ms on the read
//!   pool, longest batch <ms> ms from start to swap)`; the exit's terrain summary adds the
//!   totals ([`TerrainLod::summary`]). Test aid `NVF_PLAY_TEST_TERRAIN_LEVELS=1`: each time
//!   the levels settle after redraws (a batch in and nothing left to redraw), `terrain
//!   levels: settled: <f> quadrants drawn 4 x 4, <c> 2 x 2 after <b> redraws (camera at x,
//!   y; revision <r>)`, for the smoke scenarios to anchor on finished movement. The
//!   revision counts the swaps; [`TerrainLod::settled_revision`] tells the wireframe which
//!   one it can say it outlined.


//! 4 × 4 near (#2676): the loaded landscape drawn at 4 × 4 near the camera and 2 × 2 further
//! away, on the one 4 × 4 surface the collision uses (`nvf_play::smooth_terrain`, the
//! settings page's Smooth terrain row). [design, #2676; NVForever's own rule, not the
//! original's behaviour; the distances are to be tuned from pictures.]
//!
//! - **Levels**: each loaded quadrant is drawn with every vertex of the 4 × 4 surface
//!   (`QuadrantDraw::FULL`) or every other one (`QuadrantDraw::HALF`, exactly the 2 × 2
//!   surface: `fnv_world::land_surface::QuadrantDraw`).
//! - **Rule** (`nvf_play::smooth_terrain::DistanceRule`): a quadrant becomes 4 × 4 when the
//!   camera comes within `near` units of its square (seen from above; 0 over it) and 2 × 2
//!   again beyond `far` = `near` + 512, keeping its level in between, so one at the
//!   boundary does not flicker. A cell's quadrants are first drawn 2 × 2 (its meshes are
//!   built with it, on the read pool, `first_draw`); new cells load at the edge of the
//!   loaded grid, far from the camera.
//! - **No cracks**: a 4 × 4 quadrant's side next to a 2 × 2 quadrant, or next to a quadrant
//!   not loaded (it loads as 2 × 2), is drawn coarse: its in-between vertices on the 2 × 2
//!   side's straight segments. A level change therefore also redraws the 4 × 4 neighbours
//!   whose sides depend on it.
//! - **Redraws** run as one batch at a time: the quadrants whose wanted drawing differs from
//!   the drawn one are rebuilt on the read pool (`nvf_assets::read_pool`, the workers that
//!   read cells ahead), from what the cell was spawned with (`crate::terrain::TerrainSource`;
//!   no record is read again). When the whole batch is built, its meshes are spawned hidden,
//!   with the visibility range (the cell fade's dither step) their quadrant's old meshes
//!   have, so the right pipeline is chosen when they are first drawn. The old meshes stay
//!   until every new mesh is on the GPU: uploaded and given its buffer slabs, as the render
//!   world says ([`MeshReadiness`]; the shared upload limit can hold meshes back for frames,
//!   world.rs `UPLOAD_BYTES_PER_FRAME`). Then, in one frame, the batch is checked against
//!   the cells loaded now (a quadrant whose sides no longer fit its neighbours' drawing
//!   after the swap, because a cell unloaded or loaded again meanwhile, is left as it was
//!   and its new meshes dropped, until no such quadrant is left) and the rest are shown
//!   while their old meshes are despawned: neighbours that depend on each other change
//!   together. After [`WAIT_CAP_FRAMES`] frames without the GPU's word the batch is given up:
//!   the old meshes stay, the new are dropped, and no redraw is planned for a while (twice
//!   as long after each such batch, at most [`MAX_BACKOFF_FRAMES`]; the first is warned, the
//!   rest counted in the exit summary). Levels are looked at again once a batch is in. Only
//!   cells in the streamer's loaded or spawning lists count; a retired cell (its children
//!   being despawned over frames) is forgotten at once, and its quadrants leave a waiting
//!   batch and its watch. The new meshes' visibility range comes from the cell's fade as
//!   the streamer has it this frame (the system runs after `fade::fade_cells`, its commands
//!   applied), else the old meshes' fully drawn one, so a fade finishing meanwhile does
//!   not leave them on a fade step.
//! - **Collision** stays on the 4 × 4 surface for every loaded cell: actors near the player
//!   stand on what is drawn once their quadrant is redrawn; at a distance the drawn 2 × 2
//!   ground is within about a unit of it (world.md §3 "Smoothing").
//! - **Log**: `terrain levels: first redraw: …` at the first batch, then at most every
//!   [`LOG_EVERY`] seconds while redraws happen `terrain levels: <f> quadrants drawn 4 x 4,
//!   <c> 2 x 2; <b> redraws of <n> quadrants in the last <s> s (build <ms> ms on the read
//!   pool, longest batch <ms> ms from start to swap)`; the exit's terrain summary adds the
//!   totals ([`TerrainLod::summary`]). Test aid `NVF_PLAY_TEST_TERRAIN_LEVELS=1`: each time
//!   the levels settle after redraws (a batch in and nothing left to redraw), `terrain
//!   levels: settled: <f> quadrants drawn 4 x 4, <c> 2 x 2 after <b> redraws (camera at x,
//!   y; revision <r>)`, for the smoke scenarios to anchor on finished movement. The
//!   revision counts the swaps; [`TerrainLod::settled_revision`] tells the wireframe which
//!   one it can say it outlined.
use crate::terrain::QuadMeshes;
//! 4 × 4 near (#2676): the loaded landscape drawn at 4 × 4 near the camera and 2 × 2 further
//! away, on the one 4 × 4 surface the collision uses (`nvf_play::smooth_terrain`, the
//! settings page's Smooth terrain row). [design, #2676; NVForever's own rule, not the
//! original's behaviour; the distances are to be tuned from pictures.]
//!
//! - **Levels**: each loaded quadrant is drawn with every vertex of the 4 × 4 surface
//!   (`QuadrantDraw::FULL`) or every other one (`QuadrantDraw::HALF`, exactly the 2 × 2
//!   surface: `fnv_world::land_surface::QuadrantDraw`).
//! - **Rule** (`nvf_play::smooth_terrain::DistanceRule`): a quadrant becomes 4 × 4 when the
//!   camera comes within `near` units of its square (seen from above; 0 over it) and 2 × 2
//!   again beyond `far` = `near` + 512, keeping its level in between, so one at the
//!   boundary does not flicker. A cell's quadrants are first drawn 2 × 2 (its meshes are
//!   built with it, on the read pool, `first_draw`); new cells load at the edge of the
//!   loaded grid, far from the camera.
//! - **No cracks**: a 4 × 4 quadrant's side next to a 2 × 2 quadrant, or next to a quadrant
//!   not loaded (it loads as 2 × 2), is drawn coarse: its in-between vertices on the 2 × 2
//!   side's straight segments. A level change therefore also redraws the 4 × 4 neighbours
//!   whose sides depend on it.
//! - **Redraws** run as one batch at a time: the quadrants whose wanted drawing differs from
//!   the drawn one are rebuilt on the read pool (`nvf_assets::read_pool`, the workers that
//!   read cells ahead), from what the cell was spawned with (`crate::terrain::TerrainSource`;
//!   no record is read again). When the whole batch is built, its meshes are spawned hidden,
//!   with the visibility range (the cell fade's dither step) their quadrant's old meshes
//!   have, so the right pipeline is chosen when they are first drawn. The old meshes stay
//!   until every new mesh is on the GPU: uploaded and given its buffer slabs, as the render
//!   world says ([`MeshReadiness`]; the shared upload limit can hold meshes back for frames,
//!   world.rs `UPLOAD_BYTES_PER_FRAME`). Then, in one frame, the batch is checked against
//!   the cells loaded now (a quadrant whose sides no longer fit its neighbours' drawing
//!   after the swap, because a cell unloaded or loaded again meanwhile, is left as it was
//!   and its new meshes dropped, until no such quadrant is left) and the rest are shown
//!   while their old meshes are despawned: neighbours that depend on each other change
//!   together. After [`WAIT_CAP_FRAMES`] frames without the GPU's word the batch is given up:
//!   the old meshes stay, the new are dropped, and no redraw is planned for a while (twice
//!   as long after each such batch, at most [`MAX_BACKOFF_FRAMES`]; the first is warned, the
//!   rest counted in the exit summary). Levels are looked at again once a batch is in. Only
//!   cells in the streamer's loaded or spawning lists count; a retired cell (its children
//!   being despawned over frames) is forgotten at once, and its quadrants leave a waiting
//!   batch and its watch. The new meshes' visibility range comes from the cell's fade as
//!   the streamer has it this frame (the system runs after `fade::fade_cells`, its commands
//!   applied), else the old meshes' fully drawn one, so a fade finishing meanwhile does
//!   not leave them on a fade step.
//! - **Collision** stays on the 4 × 4 surface for every loaded cell: actors near the player
//!   stand on what is drawn once their quadrant is redrawn; at a distance the drawn 2 × 2
//!   ground is within about a unit of it (world.md §3 "Smoothing").
//! - **Log**: `terrain levels: first redraw: …` at the first batch, then at most every
//!   [`LOG_EVERY`] seconds while redraws happen `terrain levels: <f> quadrants drawn 4 x 4,
//!   <c> 2 x 2; <b> redraws of <n> quadrants in the last <s> s (build <ms> ms on the read
//!   pool, longest batch <ms> ms from start to swap)`; the exit's terrain summary adds the
//!   totals ([`TerrainLod::summary`]). Test aid `NVF_PLAY_TEST_TERRAIN_LEVELS=1`: each time
//!   the levels settle after redraws (a batch in and nothing left to redraw), `terrain
//!   levels: settled: <f> quadrants drawn 4 x 4, <c> 2 x 2 after <b> redraws (camera at x,
//!   y; revision <r>)`, for the smoke scenarios to anchor on finished movement. The
//!   revision counts the swaps; [`TerrainLod::settled_revision`] tells the wireframe which
//!   one it can say it outlined.
use crate::terrain::TerrainSource;
use bevy::prelude::*;
use bevy::render::mesh::{allocator::MeshAllocator, RenderMesh};
use bevy::render::render_asset::RenderAssets;
use bevy::tasks::Task;
use fnv_world::land_surface::{QuadrantDraw, QUADRANT_EAST, QUADRANT_NORTH, QUADRANT_SOUTH, QUADRANT_WEST};
use nvf_play::smooth_terrain::DistanceRule;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Frames a built batch waits for the GPU's word that its meshes are in [engineering choice:
/// about two seconds at 60 frames a second; a fallback should the readiness never be reported,
/// not the expected path]. Past it the batch is given up (the first time with a warning): the
/// old meshes stay, the new ones go, and redraws pause ([`MAX_BACKOFF_FRAMES`]).
pub const WAIT_CAP_FRAMES: u32 = 120;

/// The longest pause (frames) before redraws are planned again after batches given up in a
/// row [engineering choice: about a minute at 60 frames a second].
pub const MAX_BACKOFF_FRAMES: u32 = 3600;

/// Seconds between two `terrain levels:` lines while redraws happen [design].
pub const LOG_EVERY: f64 = 10.0;

/// The test aid for the settled lines (module notes).
pub const LEVELS_AID: &str = "NVF_PLAY_TEST_TERRAIN_LEVELS";

/// A quadrant's side length (units): half a cell.
const QUADRANT_SIZE: f32 = fnv_world::CELL_SIZE / 2.0;

/// Which of a waiting batch's meshes the render world has (module notes): the main world
/// names the meshes with a new generation, the render world answers for that generation.
#[derive(Resource, Clone, Default)]
pub struct MeshReadiness(pub Arc<Mutex<Readiness>>);

#[derive(Default)]
pub struct Readiness {
    generation: u64,
    pub watched: Vec<AssetId<Mesh>>,
    /// The generation the render world last answered, and how many of its meshes were in.
    answered: u64,
    pub ready: usize,
    pub no_renderer: bool,
}

impl MeshReadiness {
    /// Watch `meshes` from now on (a new generation).
    pub fn watch(&self, meshes: Vec<AssetId<Mesh>>) {
        let mut r = self.0.lock().expect("terrain mesh readiness");
        r.generation += 1;
        r.watched = meshes;
        r.ready = 0;
    }

    /// Whether every watched mesh is on the GPU (always without a renderer).
    pub fn all_ready(&self) -> bool {
        let r = self.0.lock().expect("terrain mesh readiness");
        r.no_renderer || r.watched.is_empty() || (r.answered == r.generation && r.ready == r.watched.len())
    }

    pub fn clear(&self) {
        let mut r = self.0.lock().expect("terrain mesh readiness");
        r.generation += 1;
        r.watched.clear();
    }
}

/// Render world: count the watched meshes that are uploaded and have their buffer slabs
/// (as the Pip-Boy's readiness check counts its shapes', pipboy_ready.rs).
pub fn report_ready(shared: Res<MeshReadiness>, meshes: Res<RenderAssets<RenderMesh>>, allocator: Res<MeshAllocator>) {
    let mut r = shared.0.lock().expect("terrain mesh readiness");
    if r.watched.is_empty() || (r.answered == r.generation && r.ready == r.watched.len()) {
        return;
    }
    r.ready = r.watched.iter().filter(|id| meshes.get(**id).is_some() && allocator.mesh_slabs(id).is_some()).count();
    r.answered = r.generation;
}

/// The drawing every quadrant of a cell starts with: 2 × 2 under 4 × 4 near (module
/// notes), in full otherwise.
pub fn first_draw() -> QuadrantDraw {
    if nvf_play::smooth_terrain::distance_rule().is_some() {
        QuadrantDraw::HALF
    } else {
        QuadrantDraw::FULL
    }
}

/// Horizontal distance (units) from game-space point `p` to quadrant `q` of the cell whose
/// south-west corner is `origin`: 0 over it.
pub fn quadrant_distance(origin: Vec2, q: u8, p: Vec2) -> f32 {
    let min = origin + Vec2::new((q % 2) as f32, (q / 2) as f32) * QUADRANT_SIZE;
    let max = min + Vec2::splat(QUADRANT_SIZE);
    (p - p.clamp(min, max)).length()
}

/// The quadrant across `side` of quadrant `q` (0 south-west … 3 north-east): the grid offset
/// of its cell (0, 0 for the same cell) and its quadrant there.
pub fn neighbour(q: u8, side: usize) -> ((i32, i32), u8) {
    let (col, row) = (q % 2, q / 2);
    match side {
        QUADRANT_EAST if col == 0 => ((0, 0), q + 1),
        QUADRANT_EAST => ((1, 0), q - 1),
        QUADRANT_WEST if col == 1 => ((0, 0), q - 1),
        QUADRANT_WEST => ((-1, 0), q + 1),
        QUADRANT_NORTH if row == 0 => ((0, 0), q + 2),
        QUADRANT_NORTH => ((0, 1), q - 2),
        _ if row == 1 => ((0, 0), q - 2),
        _ => ((0, -1), q + 2),
    }
}

/// How a quadrant is to be drawn: 4 × 4 (`fine`) with each side coarse where the quadrant
/// across it is not 4 × 4 (`neighbour_fine`; `None`: not loaded, drawn 2 × 2 when it loads),
/// or 2 × 2.
pub fn wanted_draw(fine: bool, neighbour_fine: [Option<bool>; 4]) -> QuadrantDraw {
    if !fine {
        return QuadrantDraw::HALF;
    }
    QuadrantDraw { step: 1, coarse: neighbour_fine.map(|n| n != Some(true)) }
}

/// Whether quadrant drawing `d`'s side `side` fits the drawing `across` of the quadrant
/// across it (`None`: none loaded): a 4 × 4 side is coarse exactly where the other side is
/// not 4 × 4; a 2 × 2 side fits anything.
pub fn side_fits(d: QuadrantDraw, side: usize, across: Option<QuadrantDraw>) -> bool {
    d.step != 1 || d.coarse[side] == across.is_none_or(|n| n.step != 1)
}

/// One loaded cell under 4 × 4 near.
pub struct LodCell {
    pub grid: (i32, i32),
    pub source: Arc<TerrainSource>,
    /// Each quadrant's level by the rule (4 × 4: true).
    pub fine: [bool; 4],
    /// How each quadrant is drawn now, and its mesh entities.
    pub drawn: [QuadrantDraw; 4],
    pub entities: [Vec<Entity>; 4],
}

/// A quadrant redrawn by a batch: its cell, quadrant and new drawing.
pub type Job = (Entity, u8, QuadrantDraw);

/// A redrawn quadrant's new meshes, spawned hidden.
pub struct NewQuad {
    pub job: Job,
    pub entities: Vec<Entity>,
    pub meshes: Vec<AssetId<Mesh>>,
}

/// A redraw under way: being built, or built and waiting for the GPU before the swap.
pub enum Batch {
    Building { started: Instant, jobs: Vec<(Job, Task<QuadMeshes>)>, built: Vec<(Job, QuadMeshes)> },
    Waiting { started: Instant, built_ms: f64, frames: u32, new: Vec<NewQuad> },
}

/// Counts for the log.
#[derive(Default, Clone, Copy)]
pub struct Counts {
    pub batches: u64,
    pub quadrants: u64,
    build_ms: f64,
    longest_ms: f64,
}

/// 4 × 4 near's state (`crate::terrain::TerrainCache::lod`).
pub struct TerrainLod {
    rule: DistanceRule,
    pub cells: HashMap<Entity, LodCell>,
    pub by_grid: HashMap<(i32, i32), Entity>,
    pub batch: Option<Batch>,
    total: Counts,
    since_log: Counts,
    last_log: Option<Instant>,
    /// Batches swapped in since the last settled state (the test aid's line).
    pub since_settled: u64,
    /// Quadrants left as they were at a swap (their sides no longer fit), and batches given
    /// up waiting for the GPU, over the run.
    pub dropped: u64,
    pub gave_up: u64,
    /// Frames left before redraws are planned again, and the length of the last such pause
    /// (0 after a batch swapped in).
    pub pause: u32,
    pub pause_len: u32,
    /// Batches swapped in so far, and the one the levels last settled at (no batch, nothing
    /// to redraw); `None` while redraws are under way.
    pub revision: u64,
    pub settled: Option<u64>,
    /// The cells alive this frame (a buffer kept between frames).
    pub alive: HashSet<Entity>,
}

impl TerrainLod {
    pub fn new(rule: DistanceRule) -> TerrainLod {
        TerrainLod {
            rule,
            cells: HashMap::new(),
            by_grid: HashMap::new(),
            batch: None,
            total: Counts::default(),
            since_log: Counts::default(),
            last_log: None,
            since_settled: 0,
            dropped: 0,
            gave_up: 0,
            pause: 0,
            pause_len: 0,
            revision: 0,
            settled: None,
            alive: HashSet::new(),
        }
    }

    /// A cell spawned with every quadrant drawn as `draw`, from `source`; `entities` its
    /// quadrants' mesh entities.
    pub fn add_cell(&mut self, cell: Entity, source: Arc<TerrainSource>, draw: QuadrantDraw, entities: [Vec<Entity>; 4]) {
        let grid = ((source.origin.x / fnv_world::CELL_SIZE).round() as i32, (source.origin.y / fnv_world::CELL_SIZE).round() as i32);
        let fine = draw.step == 1;
        if let Some(old) = self.by_grid.insert(grid, cell).filter(|old| *old != cell) {
            self.cells.remove(&old);
        }
        self.cells.insert(cell, LodCell { grid, source, fine: [fine; 4], drawn: [draw; 4], entities });
    }

    /// How a cell's quadrants are drawn now; `None`: not one of its cells.
    pub fn drawn(&self, cell: Entity) -> Option<[QuadrantDraw; 4]> {
        self.cells.get(&cell).map(|c| c.drawn)
    }

    /// The revision (batches swapped in) the levels have settled at: no batch under way and
    /// nothing to redraw; `None` while redraws are under way.
    pub fn settled_revision(&self) -> Option<u64> {
        self.settled
    }

    /// Quadrants drawn 4 × 4 and 2 × 2 now.
    pub fn levels(&self) -> (usize, usize) {
        let fine = self.cells.values().flat_map(|c| c.drawn).filter(|d| d.step == 1).count();
        (fine, self.cells.len() * 4 - fine)
    }

    /// The exit summary's part: `4 x 4 near: <b> redraws, <n> quadrants rebuilt (build <ms>
    /// ms on the read pool), longest batch <ms> ms, <d> left as they were, <g> given up
    /// waiting for the GPU; now <f> 4 x 4, <c> 2 x 2`.
    pub fn summary(&self) -> String {
        let (fine, coarse) = self.levels();
        let t = self.total;
        format!(
            "4 x 4 near: {} redraws, {} quadrants rebuilt (build {:.0} ms on the read pool), longest batch {:.0} ms, {} left as they were, {} given up waiting for the GPU; now {fine} 4 x 4, {coarse} 2 x 2",
            t.batches, t.quadrants, t.build_ms, t.longest_ms, self.dropped, self.gave_up
        )
    }

    /// Forget the cells that are gone or retired (`alive` false).
    pub fn prune(&mut self, alive: impl Fn(Entity) -> bool) {
        self.cells.retain(|e, _| alive(*e));
        let cells = &self.cells;
        self.by_grid.retain(|_, e| cells.contains_key(e));
    }

    /// The quadrant across `side` of quadrant `q` of cell `e`, if loaded.
    pub fn across(&self, e: Entity, q: u8, side: usize) -> Option<(Entity, u8)> {
        let c = self.cells.get(&e)?;
        let ((dx, dy), q2) = neighbour(q, side);
        if (dx, dy) == (0, 0) {
            return Some((e, q2));
        }
        self.by_grid.get(&(c.grid.0 + dx, c.grid.1 + dy)).map(|n| (*n, q2))
    }

    /// Take the rule's levels for the camera at game-space `cam` (x, y) and list the
    /// quadrants whose wanted drawing differs from the drawn one.
    pub fn plan(&mut self, cam: Vec2) -> Vec<Job> {
        let rule = self.rule;
        for c in self.cells.values_mut() {
            for q in 0..4u8 {
                let d = quadrant_distance(c.source.origin, q, cam);
                c.fine[q as usize] = rule.fine(d, c.fine[q as usize]);
            }
        }
        let mut out = Vec::new();
        for (&e, c) in &self.cells {
            for q in 0..4u8 {
                let across = [QUADRANT_NORTH, QUADRANT_EAST, QUADRANT_SOUTH, QUADRANT_WEST].map(|side| self.across(e, q, side).map(|(n, q2)| self.cells[&n].fine[q2 as usize]));
                let want = wanted_draw(c.fine[q as usize], across);
                if want != c.drawn[q as usize] {
                    out.push((e, q, want));
                }
            }
        }
        out
    }

    /// Which of a batch's `jobs` can be swapped in now (module notes): each kept job's
    /// drawing must fit, on every side, the drawing the quadrant across will have after the
    /// swap (a kept job's new one, otherwise the drawn one), and the quadrant across must
    /// fit it back; a job that does not, or whose cell is gone, is dropped, until every
    /// kept one fits.
    pub fn fitting(&self, jobs: &[Job]) -> Vec<bool> {
        let mut keep: Vec<bool> = jobs.iter().map(|(e, _, _)| self.cells.contains_key(e)).collect();
        loop {
            let planned: HashMap<(Entity, u8), QuadrantDraw> = jobs.iter().zip(&keep).filter(|(_, k)| **k).map(|(&(e, q, d), _)| ((e, q), d)).collect();
            let after = |e: Entity, q: u8| planned.get(&(e, q)).copied().or_else(|| self.cells.get(&e).map(|c| c.drawn[q as usize]));
            let mut changed = false;
            for (k, &(e, q, d)) in jobs.iter().enumerate() {
                if !keep[k] {
                    continue;
                }
                let fits = (0..4).all(|side| {
                    let across = self.across(e, q, side).and_then(|(n, q2)| after(n, q2));
                    side_fits(d, side, across) && across.is_none_or(|a| side_fits(a, (side + 2) % 4, Some(d)))
                });
                if !fits {
                    keep[k] = false;
                    changed = true;
                }
            }
            if !changed {
                return keep;
            }
        }
    }
}

/// Swap a waiting batch in, in one frame (module notes): the quadrants that still fit are
/// shown and their old meshes despawned; the others keep their old meshes and lose the new.
pub fn swap(commands: &mut Commands, lod: &mut TerrainLod, new: Vec<NewQuad>, started: Instant, built_ms: f64) {
    let jobs: Vec<Job> = new.iter().map(|n| n.job).collect();
    let keep = lod.fitting(&jobs);
    let mut swapped = 0u64;
    for (n, keep) in new.into_iter().zip(keep) {
        let (e, q, draw) = n.job;
        let cell = lod.cells.get_mut(&e).filter(|_| keep);
        let Some(c) = cell else {
            if lod.cells.contains_key(&e) {
                lod.dropped += 1;
            }
            for m in n.entities {
                commands.entity(m).try_despawn();
            }
            continue;
        };
        for old in std::mem::replace(&mut c.entities[q as usize], n.entities.clone()) {
            commands.entity(old).try_despawn();
        }
        for m in n.entities {
            commands.entity(m).insert(Visibility::Inherited);
        }
        c.drawn[q as usize] = draw;
        swapped += 1;
    }
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    for c in [&mut lod.total, &mut lod.since_log] {
        c.batches += 1;
        c.quadrants += swapped;
        c.build_ms += built_ms;
        c.longest_ms = c.longest_ms.max(ms);
    }
    lod.since_settled += 1;
    lod.revision += 1;
    log_levels(lod, swapped, ms);
}

/// The pause (frames) after a batch given up, the last one having been `last` (0: none
/// since a swap): [`WAIT_CAP_FRAMES`] at first, then twice as long each time, at most
/// [`MAX_BACKOFF_FRAMES`].
pub fn next_pause(last: u32) -> u32 {
    if last == 0 {
        WAIT_CAP_FRAMES
    } else {
        last.saturating_mul(2).min(MAX_BACKOFF_FRAMES)
    }
}

/// Whether the settled lines are logged (the test aid, module notes).
pub fn levels_aid() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(LEVELS_AID).is_ok_and(|v| v.trim() == "1"))
}

/// The `terrain levels:` lines (module notes).
fn log_levels(lod: &mut TerrainLod, n: u64, ms: f64) {
    let (fine, coarse) = lod.levels();
    let now = Instant::now();
    match lod.last_log {
        None => {
            info!("terrain levels: first redraw: {n} quadrants rebuilt in {ms:.0} ms; {fine} quadrants drawn 4 x 4, {coarse} 2 x 2 (near {}, far {})", lod.rule.near, lod.rule.far);
        }
        Some(t) if now.duration_since(t).as_secs_f64() >= LOG_EVERY => {
            let s = lod.since_log;
            info!(
                "terrain levels: {fine} quadrants drawn 4 x 4, {coarse} 2 x 2; {} redraws of {} quadrants in the last {:.0} s (build {:.0} ms on the read pool, longest batch {:.0} ms from start to swap)",
                s.batches,
                s.quadrants,
                now.duration_since(t).as_secs_f64(),
                s.build_ms,
                s.longest_ms
            );
        }
        Some(_) => return,
    }
    lod.last_log = Some(now);
    lod.since_log = Counts::default();
}
