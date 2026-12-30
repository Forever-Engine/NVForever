//! Distant LOD: the game's pre-built terrain LOD chunks and object LOD blocks drawn
//! beyond the loaded cells (docs/spec-notes/world.md §7, docs/design/layer3.md).
//!
//! Observed layout: `meshes\landscape\lod\<world>\<world>.level<L>.x<X>.y<Y>.nif` for
//! L = 4, 8, 16, 32 covers the L × L cells from (X, Y), its root
//! node translated to the chunk's south-west corner, with its own 256 × 256 diffuse and
//! normal textures at every level; object LOD blocks exist at level 4 only
//! (`...\blocks\<world>.level4.x<X>.y<Y>.nif`). X and Y are the world's LOD origin
//! plus multiples of L: the south-west cell its `lodsettings\<world>.dlodsettings` names
//! ([`settings_origin`]). WastelandNV's is (-64, -64), a multiple of every level; Freeside's
//! is (-10, -8), so its files are x-10, x-6, x-2, x2 … [observed: the archives' file
//! names and the settings files; #1533: aligned to multiples of 4 there, no block or game
//! chunk was found, and from Freeside the Strip's towers showed only their lights].
//! A set of object blocks can stand on another grid than its settings file names: Tale of
//! Two Wastelands' blocks for `WashMonTop` are at x 11, 15, 19 … where Fallout 3's settings
//! file says 4 [observed: the archives' file names and the settings file, #9322]. When no
//! object block file stands on the settings file's grid, the blocks take the grid of the
//! files that exist ([`blocks_origin`], [`LodGrids`]); the terrain keeps the settings
//! file's [hypothesis: what the original does with such a set is not known; observer check
//! 9322-blocks-off-the-lod-grid].
//! Near the camera, chunks generated from
//! the LAND records (`lodgen.rs`, docs/design/generated-lod.md) replace the game's
//! level-4 terrain chunks once baked or read from NVForever's cache.
//!
//! Which chunks are drawn [hypothesis; names and values from the owner's
//! `FalloutPrefs.ini`, meanings not documented, layer3.md "Distant LOD"]: a quadtree over
//! the level-32 grid. No terrain chunk farther than the terrain reach
//! ([`LodSettings::terrain_reach`]: [`LodSettings::terrain_far`], 250,000, or
//! [`LodSettings::far`] when that is larger) is drawn; a chunk coarser than level 4 is
//! replaced by its four quarters while the camera is nearer (horizontally, to the
//! chunk's closest point) than max([`LodSettings::near`] (fBlockLoadDistanceLow),
//! [`LodSettings::split`] (fSplitDistanceMult) × the chunk's side). Every level has 256
//! texels per chunk side, so each level takes over where its texels look about as large
//! as the finer level's did at its own limit. At the owner's values level 4 reaches
//! 50,000 units, level 8 98,304, level 16 196,608 and level 32 the rest of the 250,000.
//! The two INI values agree on where level 4 ends at the "Very High" (8 cells × 1.5 =
//! 49,152 against 50,000) and "Low" presets (24,576 against 25,000), not at "Medium" and
//! "High" (32,768 against 50,000) [observed: `low.ini` … `VeryHigh.ini` in the game
//! folder]. The choice is redone when the camera enters another cell; levels switch at
//! once. Object blocks are drawn over every 4 × 4-cell square nearer than `far`
//! (fBlockLoadDistance, 125,000), whatever the terrain level there. The terrain's reach
//! of 250,000 is a calibrated default: at one pose, the hill above Goodsprings (-65347,
//! 5770, z 13970, heading 27°), our render's skyline matched the original's from the
//! first tested `--lod-distance` of 250,000, and 150,000, 175,000 and 200,000 did not
//! (that sweep, before the two reaches were split, also moved the object blocks and the
//! distant water) [observed: capture of the original and our runs, 2026-11-19, #3055].
//! How far the original actually draws terrain, and whether it is one reach for every
//! place and preset, is [hypothesis]; no INI key gives 250,000 [observed: the game's INI
//! files]. Distant water (water.rs) covers the cells under the chosen chunks
//! ([`LodState::chosen_chunks`]).
//!
//! Neighbouring chunks do not share their edge vertices, at the same level or across
//! levels [observed: level4.x8.y8 / x12.y8 share 14 of 16 + 52 edge positions], so every
//! chunk gets skirts: its open edges hang down by [`skirt_depth`], hiding the cracks.
//!
//! Interim rules [hypothesis, to compare with screenshots]: terrain chunks are drawn with
//! a negative depth bias so loaded terrain wins where both exist, and where a chunk
//! overlaps cells that are fully drawn only its triangles reaching outside them are kept,
//! with the vertices inside sunk below the loaded terrain. LOD gives way to a cell only
//! once the cell is actually loaded and has faded in (fade.rs), never ahead of it: cells
//! stream in one per frame, and cutting the LOD for the cells merely wanted left holes at
//! the edge of the loaded area until they arrived. In a square with loaded cells the
//! object block is split by cell, and each cell's part crossfades with the cell;
//! elsewhere the block is drawn whole. The split is the block's own: its shape is a
//! BSSegmentedTriShape whose segment i holds the objects of cell (i / 4, i mod 4) of the
//! square, each object whole, also where it reaches into the next cell [observed: no
//! vertex is used by two segments and none of the 544,846 connected pieces of the 355
//! block shapes lies in two, though 23,121 reach over more than one cell; world.md §7
//! "Objects"]. So an object's LOD goes exactly when the cell that draws its full model
//! has loaded [hypothesis that the game hides a loaded cell's segment]. Splitting by
//! triangle centre instead cut such objects in two at the edge of the loaded cells: the
//! cliffs on the peak north-west of Goodsprings, placed in cell (-20, 1), lost the part
//! inside cell (-19, 1) while their own cell was not loaded [observed: owner's frames,
//! 2026-10-10].
//! Blocks are alpha-tested: their atlas cuts trees, pylons and lattices out in its alpha
//! channel, though the meshes have no NiAlphaProperty (world.md §7 "Objects"; the model
//! loader does it for the "LOD_Building" shader flag, `nif_spawn::shape_alpha_mode`).
//! A block's model (with its CPU meshes, which the split needs) is prepared on a worker
//! thread (`ModelCtx::model_with_cpu_ready`); its square waits until it is, as squares
//! wait for the rebuild budget (#1048). So does a game terrain chunk's model.
//!
//! Terrain chunk shading [observed, world.md §7]: the chunk meshes carry no vertex
//! normals and their normal maps are in model space (red = east, green = north, blue =
//! up), so each chunk mesh gets a constant up normal and an east tangent, which makes
//! the renderer's tangent-space normal mapping read the map as model-space normals. The
//! untextured second shape in each chunk (flat at the water height) is not drawn; the
//! water planes cover it [hypothesis: a water LOD surface].
//!
//! Diffuse textures (#3096) [design]: a game terrain chunk is spawned, and counts as
//! covering the chunks it replaces, only once no shape it draws waits for its diffuse
//! ([`Surface`]); until then the old chunks stay drawn. A shape whose diffuse is missing
//! (not named, or its file failed to load, a failure that is not retried) would draw
//! white, so it is drawn with a neutral fallback colour instead ([`fallback_material`]:
//! a copy owned by the shape's entity alone, released with it), logged once per chunk
//! when spawned, with the texture's path and error, and the chunk counts as covering like
//! any other. A player's report showed distant hills flat white at night
//! [observed: report R-ZXT6AC4J's screenshot]; its cause is not confirmed.

use crate::lodgen::{self, Baker, GenJob};
use crate::world::WorldData;
use bevy::asset::RenderAssetUsages;
use bevy::math::Affine3A;
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;
use fnv_world::{cell_of, CELL_SIZE};
use nvf_assets::NifMaterial;
use nvf_assets::PreparedModel;
use nvf_assets::PreparedShape;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Terrain LOD levels in the data, finest first [observed: WastelandNV has 1,024 / 256 /
/// 64 / 16 chunks; its `.dlodsettings` reads 4 and 32 as the smallest and largest].
pub const LEVELS: [i32; 4] = [4, 8, 16, 32];
/// The finest level: object blocks and generated terrain use its squares (so does the
/// sun heightfield's object-block rasterising, `sun_heightfield.rs`).
pub const LEVEL: i32 = LEVELS[0];
/// Cells in a level-4 square (bit `y * LEVEL + x` of the masks below).
pub const CELLS: usize = (LEVEL * LEVEL) as usize;

pub type Grid = (i32, i32);
/// A terrain chunk: level, then its south-west cell.
pub type Chunk = (i32, i32, i32);
/// Each cell's part of a square's object block: mesh, material, transform.
pub type Pieces = Vec<Vec<(Handle<Mesh>, Handle<NifMaterial>, Transform)>>;

/// Distances that choose what distant LOD is drawn (game units). The defaults are the
/// owner's `FalloutPrefs.ini` values (the game's "Very High" preset, which ships as
/// `VeryHigh.ini` next to the game) [observed]; how the game uses them is
/// [hypothesis] (module docs, layer3.md).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LodSettings {
    /// `[TerrainManager] fBlockLoadDistance`: no object block beyond (and the terrain
    /// reaches at least this far, [`LodSettings::terrain_reach`]).
    pub far: f32,
    /// No terrain chunk beyond this (or beyond `far`, when that is larger). The default,
    /// 250,000, is calibrated at one pose, the hill above Goodsprings (-65347, 5770,
    /// z 13970, heading 27°): our render's skyline matched the original's from the first
    /// tested `--lod-distance` of 250,000; 150,000, 175,000 and 200,000 did not (that
    /// sweep also moved the object blocks and the distant water) [observed: capture of
    /// the original and our runs, 2026-11-19, #3055]. How far the original draws terrain
    /// is [hypothesis], as is one fixed number for every place and preset; the game's INI
    /// files hold no `[TerrainManager]` key that gives it [observed: `Fallout_default.ini`
    /// and the four presets].
    pub terrain_far: f32,
    /// `[TerrainManager] fBlockLoadDistanceLow`: level-4 terrain chunks within.
    pub near: f32,
    /// `[TerrainManager] fSplitDistanceMult`: coarser chunks split while the camera is
    /// nearer than this × their side.
    pub split: f32,
    /// `[TerrainManager] fTreeLoadDistance`: distant tree billboards within at the start
    /// (treelod.rs; the Tree distance slider then sets a part of `far`, #3016); 0 draws none.
    pub trees: f32,
}

/// [`LodSettings::far`]'s default (`--lod-distance`).
pub const DEFAULT_FAR: f32 = 125_000.0;

impl Default for LodSettings {
    fn default() -> LodSettings {
        LodSettings { far: DEFAULT_FAR, terrain_far: 250_000.0, near: 50_000.0, split: 1.5, trees: 40_000.0 }
    }
}

impl LodSettings {
    /// How far terrain chunks are drawn: `terrain_far`, or `far` when that is larger
    /// (the terrain never stops short of the object blocks standing on it).
    pub fn terrain_reach(&self) -> f32 {
        self.terrain_far.max(self.far)
    }
}

/// Horizontal distance from `p` (game x, y) to the closest point of the square of
/// `n` × `n` cells whose south-west cell is `c` (0 inside it).
pub fn square_distance(p: Vec2, (x, y): Grid, n: i32) -> f32 {
    let (x0, y0, side) = (x as f32 * CELL_SIZE, y as f32 * CELL_SIZE, n as f32 * CELL_SIZE);
    let dx = (x0 - p.x).max(p.x - (x0 + side)).max(0.0);
    let dy = (y0 - p.y).max(p.y - (y0 + side)).max(0.0);
    (dx * dx + dy * dy).sqrt()
}

/// Level-4 squares (of 4 × 4 cells) it takes to reach `d` game units (0 for none).
pub fn squares_within(d: f32) -> i32 {
    (d / (LEVEL as f32 * CELL_SIZE)).ceil().max(0.0) as i32
}

/// The terrain chunks to draw for a camera at `p` (module docs): leaves of a quadtree
/// over the coarsest level, none of them overlapping, nearest level 4.
pub fn select_chunks(p: Vec2, s: &LodSettings, origin: Grid) -> Vec<Chunk> {
    let top = LEVELS[LEVELS.len() - 1];
    let mut out = Vec::new();
    let reach = s.terrain_reach();
    if reach <= 0.0 {
        return out;
    }
    let r = (reach / CELL_SIZE).ceil() as i32 + top;
    let (cx, cy) = cell_of(p.x, p.y);
    for x in (align(cx - r, origin.0, top)..=cx + r).step_by(top as usize) {
        for y in (align(cy - r, origin.1, top)..=cy + r).step_by(top as usize) {
            visit(p, s, reach, (top, x, y), &mut out);
        }
    }
    out
}

fn visit(p: Vec2, s: &LodSettings, reach: f32, (l, x, y): Chunk, out: &mut Vec<Chunk>) {
    let d = square_distance(p, (x, y), l);
    if d >= reach {
        return;
    }
    if l > LEVEL && d < s.near.max(s.split * l as f32 * CELL_SIZE) {
        let h = l / 2;
        for (dx, dy) in [(0, 0), (h, 0), (0, h), (h, h)] {
            visit(p, s, reach, (h, x + dx, y + dy), out);
        }
    } else {
        out.push((l, x, y));
    }
}

/// The level-4 squares (south-west cells, on the grid from `origin`) whose object blocks
/// are drawn for a camera at `p`: those nearer than `far` (not the terrain's reach,
/// module docs), nearest first, so squares put off by the rebuild budget are the far ones.
pub fn block_squares(p: Vec2, s: &LodSettings, origin: Grid) -> Vec<Grid> {
    let (cx, cy) = cell_of(p.x, p.y);
    let centre = ((cx - origin.0).div_euclid(LEVEL), (cy - origin.1).div_euclid(LEVEL));
    let r = squares_within(s.far) + 1;
    let mut out: Vec<Grid> = (-r..=r)
        .flat_map(|dx| (-r..=r).map(move |dy| (origin.0 + (centre.0 + dx) * LEVEL, origin.1 + (centre.1 + dy) * LEVEL)))
        .filter(|&sq| square_distance(p, sq, LEVEL) < s.far)
        .collect();
    out.sort_by(|&a, &b| square_distance(p, a, LEVEL).total_cmp(&square_distance(p, b, LEVEL)));
    out
}

/// The first cell of the level-`l` chunk holding cell `c`, on a grid starting at `o`.
pub fn align(c: i32, o: i32, l: i32) -> i32 {
    o + (c - o).div_euclid(l) * l
}

/// Where a world's two LOD grids start (a south-west cell each).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LodGrids {
    /// The terrain chunks' (every level).
    pub terrain: Grid,
    /// The object blocks' (level 4): the terrain's, unless the block files are named on
    /// another ([`blocks_origin`]).
    pub blocks: Grid,
}

/// The world's LOD grids: from the south-west cell of `lodsettings\<world>.dlodsettings`
/// (bytes 12–15, two i16 [observed: WastelandNV -64, -64; FreesideWorld -10, -8;
/// FreesideNorthWorld -9, -7; world.md §7]), (0, 0) without the file; the object blocks'
/// also from the names of the block files ([`blocks_origin`]).
pub fn lod_grids(game: &nvf_assets::GameData, world: &WorldData) -> LodGrids {
    named_lod_grids(game, &lod_world_name(world.index, world.world))
}

/// The lower-case editor ID of the worldspace whose LOD files `world` shows: a child with
/// Use LOD Data shows its parent's files (`WorldIndex::lod_world`, #2345). Empty when that
/// worldspace has no editor ID.
pub fn lod_world_name(index: &fnv_world::WorldIndex, world: u32) -> String {
    index.worldspaces.get(&index.lod_world(world)).and_then(|w| w.edid.clone()).unwrap_or_default().to_ascii_lowercase()
}

/// [`lod_grids`] for a LOD world named as [`lod_world_name`] gives it. Goes through the
/// names of every mounted file once: for the start of a world, not for a frame.
pub fn named_lod_grids(game: &nvf_assets::GameData, name: &str) -> LodGrids {
    let terrain = game.read(&format!("lodsettings\\{name}.dlodsettings")).as_deref().and_then(settings_origin).unwrap_or((0, 0));
    let files = game.vfs.paths(|p| block_square(name, p).is_some());
    let blocks = blocks_origin(terrain, files.iter().filter_map(|p| block_square(name, p)));
    if blocks != terrain {
        info!("distant LOD: {name}: none of its {} object blocks is on the grid from {terrain:?}; taken from the files, from {blocks:?}", files.len());
    }
    LodGrids { terrain, blocks }
}

/// The square of an object block file, the south-west cell its name gives; `None` for any
/// other path (a coarser level, a `.high.` variant, another world), by [`block_path`]'s
/// spelling exactly. `path` normalised, as [`fnv_vfs::Vfs::paths`] lists it.
pub fn block_square(world_name: &str, path: &str) -> Option<Grid> {
    let file = path.strip_prefix("meshes\\landscape\\lod\\")?.strip_prefix(world_name)?.strip_prefix("\\blocks\\")?;
    let (x, y) = file.strip_prefix(world_name)?.strip_prefix(".level4.x")?.strip_suffix(".nif")?.split_once(".y")?;
    let sq = (x.parse().ok()?, y.parse().ok()?);
    (block_path(world_name, sq.0, sq.1) == path).then_some(sq)
}

/// The origin of the object blocks' grid, given the settings file's and the squares of the
/// block files that exist (#9322): `settings` when any of them is on its grid, or there is
/// none; else the south-west cell of the grid most of them are on (of equals, the one
/// with the smallest remainders) [design; module docs].
pub fn blocks_origin(settings: Grid, squares: impl Iterator<Item = Grid>) -> Grid {
    // By the grid each is on: how many, and their smallest x and y.
    let mut grids: BTreeMap<Grid, (usize, Grid)> = BTreeMap::new();
    for (x, y) in squares {
        let (n, sw) = grids.entry((x.rem_euclid(LEVEL), y.rem_euclid(LEVEL))).or_insert((0, (x, y)));
        *n += 1;
        *sw = (sw.0.min(x), sw.1.min(y));
    }
    if grids.contains_key(&(settings.0.rem_euclid(LEVEL), settings.1.rem_euclid(LEVEL))) {
        return settings;
    }
    grids.into_iter().min_by_key(|&(on, (n, _))| (std::cmp::Reverse(n), on)).map_or(settings, |(_, (_, sw))| sw)
}

/// The object LOD block file of the level-4 square whose south-west cell is (`x`, `y`) in
/// the LOD world `world_name` (module docs).
pub fn block_path(world_name: &str, x: i32, y: i32) -> String {
    format!("meshes\\landscape\\lod\\{world_name}\\blocks\\{world_name}.level{LEVEL}.x{x}.y{y}.nif")
}

/// The south-west cell a `.dlodsettings` file names.
pub fn settings_origin(b: &[u8]) -> Option<Grid> {
    let i = |k: usize| b.get(k..k + 2).map(|s| i16::from_le_bytes([s[0], s[1]]) as i32);
    Some((i(12)?, i(14)?))
}

/// Skirt depth for a chunk of level `l` (game units) [chosen: deep enough to cover the
/// height steps seen between neighbouring chunks, 128 units per cell of chunk side].
pub fn skirt_depth(l: i32) -> f32 {
    128.0 * l as f32
}

/// What a terrain chunk was drawn for.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TerrainKey {
    /// Cells inside the chunk that are fully drawn (loaded, not fading): cut out there.
    pub full: Vec<Grid>,
    /// Generated terrain instead of the game's (level 4 only).
    pub generated: bool,
}

/// What an object block was drawn for.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct BlockKey {
    /// Cells fully drawn: the block's part there is left out.
    pub full: u16,
    /// Cells loaded at all: the block is drawn per cell.
    pub present: u16,
}

/// One terrain chunk's entities.
pub struct TerrainEntities {
    pub entities: Vec<Entity>,
    pub key: TerrainKey,
    /// Drawn: `Some(true)` generated, `Some(false)` the game's, `None` nothing (no file).
    pub drawn: Option<bool>,
}

/// One object block's entities.
#[derive(Default)]
pub struct BlockEntities {
    pub entities: Vec<Entity>,
    /// The per-cell parts: (cell index, entity).
    pub pieces: Vec<(usize, Entity)>,
    /// The fade step each cell's parts were given (fade.rs).
    pub steps: [u8; CELLS],
    pub key: BlockKey,
    pub drawn: bool,
}

pub fn despawn_all(commands: &mut Commands, entities: impl IntoIterator<Item = Entity>) {
    for e in entities {
        commands.entity(e).despawn();
    }
}

/// Object-block work over a run, for the exit log (stress runs and smoke read it).
#[derive(Default, Clone, Copy, Debug)]
pub struct BlockStats {
    /// Squares that got their first block, and blocks rebuilt for changed cells.
    pub spawned: usize,
    pub rebuilt: usize,
    /// Most blocks spawned or rebuilt in one frame.
    pub most_in_frame: usize,
    /// Squares put off to a later frame because the frame's budget was spent (one per
    /// square and frame).
    pub put_off: usize,
    /// The most frames in a row one square was put off (#1058).
    pub longest_put_off: usize,
    /// Squares in range still without their new or changed block after the last frame
    /// (put off, or waiting for their model).
    pub waiting_now: usize,
    /// Squares that waited a frame for their block's model, prepared on a worker thread
    /// (one per square and frame).
    pub waited: usize,
    /// The same for terrain chunks (one per chunk and frame).
    pub terrain_waited: usize,
    /// Frames that kept outgoing terrain chunks drawn until their replacements were in,
    /// and the most kept at once.
    pub outgoing_frames: usize,
    pub outgoing_most: usize,
    /// Slowest frames of the whole LOD update and of its block loop alone (ms), and the
    /// frames the update took longer than [`SLOW_UPDATE_MS`].
    pub update_slowest_ms: f32,
    pub blocks_slowest_ms: f32,
    pub slow_updates: usize,
}

/// The diffuse checks of game terrain chunks over a run (#3096), for the exit log.
#[derive(Default, Clone, Copy, Debug)]
pub struct SurfaceStats {
    /// Chunks drawn with the fallback colour for a missing diffuse (each counted once), and
    /// the shapes spawned with it.
    pub fallback_chunks: usize,
    pub fallback_shapes: usize,
    /// Frames a chunk waited for its diffuse to reach the image store (one per chunk and
    /// frame).
    pub texture_waits: usize,
    /// Terrain shapes spawned while their diffuse was still on its way (0 expected).
    pub drawn_without_diffuse: usize,
}

impl SurfaceStats {
    pub fn describe(&self) -> String {
        format!(
            "{} chunks drawn with the fallback colour ({} shapes), {} waits for a chunk's textures, {} shapes drawn without a diffuse texture",
            self.fallback_chunks, self.fallback_shapes, self.texture_waits, self.drawn_without_diffuse
        )
    }
}

/// An LOD update this long (ms) counts as slow in [`BlockStats`]: twice the budget.
pub const SLOW_UPDATE_MS: f32 = 2.0 * REBUILD_BUDGET_MS;

impl BlockStats {
    pub fn describe(&self) -> String {
        format!(
            "{} new, {} rebuilt, up to {} in one frame, {} put off to a later frame, {} waited for their model; slowest update {:.1} ms (blocks {:.1} ms), {} updates over {:.0} ms; terrain chunks waited {} times for their model, outgoing chunks kept drawn in {} frames (up to {} at once); a square put off up to {} frames in a row, {} squares still waiting for their block at the end",
            self.spawned, self.rebuilt, self.most_in_frame, self.put_off, self.waited, self.update_slowest_ms, self.blocks_slowest_ms, self.slow_updates, SLOW_UPDATE_MS, self.terrain_waited, self.outgoing_frames, self.outgoing_most, self.longest_put_off, self.waiting_now
        )
    }
}

/// The cells of a level-4 square an object block holds anything for ([`BlockContents`]),
/// from its shapes' segments (triangle ranges, one per cell in [`segment_cell`] order): a
/// non-empty segment sets its cell's bit; a shape with no segments or more than the
/// square has cells sets every bit (its objects cannot be told apart by cell).
pub fn segment_mask<'a>(shapes: impl IntoIterator<Item = &'a [std::ops::Range<usize>]>) -> u16 {
    let mut mask = 0u16;
    for segments in shapes {
        if segments.is_empty() || segments.len() > CELLS {
            return u16::MAX;
        }
        for (i, r) in segments.iter().enumerate() {
            if !r.is_empty() {
                mask |= 1 << segment_cell(i);
            }
        }
    }
    mask
}

/// Threads baking generated terrain (lodgen::Baker, at the lowest priority).
const BAKE_THREADS: usize = 2;
/// Finished bakes taken per frame: each uploads two textures and builds a mesh on the main
/// thread, and cached chunks finish many at once.
pub const BAKES_PER_FRAME: usize = 2;

/// Main-thread time (ms) a frame spends rebuilding terrain chunks and object blocks for
/// the loaded cells; the rest wait for the next frames, the old meshes drawn meanwhile (the
/// LOD terrain sits behind loaded terrain by its depth bias). Crossing a cell rebuilt every
/// changed chunk in one frame, 60–71 ms (`lod::update_lod` in `profile hitch` lines,
/// tools/stress tour Goodsprings–Primm, 2026-10-27) [observed]; the budget is an
/// engineering choice. At least one terrain chunk and at least one object block go through
/// each frame (when one is waiting with its model ready), whatever the other spent, so both
/// always move on: blocks come after terrain, and terrain alone used to spend the budget
/// for them while flying fast (#1058).
pub const REBUILD_BUDGET_MS: f32 = 4.0;

/// Generated terrain chunks: bakes in flight, chunks ready to draw.
pub struct GenState {
    pub job: GenJob,
    /// Generated chunks replace the game's level-4 chunks within this many squares of the
    /// camera's square.
    pub radius: i32,
    pub baker: Baker,
    /// Chunks handed to the baker whose results have not been taken.
    pub pending: HashSet<Grid>,
    pub ready: HashMap<Grid, GenChunk>,
    /// Chunks without LAND, whose bake failed or that a mod ships its own ground for: the
    /// game's (or the mod's) chunk is drawn.
    pub skip: HashSet<Grid>,
    /// Whether a chunk has been left to a mod's ground (logged once).
    pub told_of_mod: bool,
    /// Chunks baked this run, and read from the cache.
    pub baked: usize,
    pub cached: usize,
}

impl GenState {
    pub fn new(job: GenJob, radius: i32) -> GenState {
        let baker = Baker::new(job.clone(), BAKE_THREADS);
        GenState { job, radius, baker, pending: HashSet::new(), ready: HashMap::new(), skip: HashSet::new(), told_of_mod: false, baked: 0, cached: 0 }
    }

    pub fn pending(&self) -> usize {
        self.pending.len()
    }
}

pub struct GenChunk {
    pub heights: Vec<Option<Vec<f32>>>,
    pub material: Handle<NifMaterial>,
    /// The mesh with every cell, for chunks clear of the loaded cells.
    pub full: Option<Handle<Mesh>>,
}

/// Strictly inside the cells of `full` (game x/y): every cell whose closed square holds
/// the point is in it, so points on the outer edge of those cells are outside.
pub fn inside(p: Vec3, full: &HashSet<Grid>) -> bool {
    let touching = |v: f32| {
        let f = (v / CELL_SIZE).floor();
        let i = f as i32;
        if f * CELL_SIZE == v { (i - 1, i) } else { (i, i) }
    };
    let ((x0, x1), (y0, y1)) = (touching(p.x), touching(p.y));
    (x0..=x1).all(|x| (y0..=y1).all(|y| full.contains(&(x, y))))
}

/// The level-4 square holding a cell (on the grid from `o`) and the cell's bit in the
/// square masks.
pub fn chunk_bit(c: Grid, o: Grid) -> (Grid, u16) {
    let ch = (align(c.0, o.0, LEVEL), align(c.1, o.1, LEVEL));
    (ch, 1 << ((c.1 - ch.1) * LEVEL + (c.0 - ch.0)))
}

/// Cell `i` of a level-4 square.
pub fn chunk_cell((cx, cy): Grid, i: usize) -> Grid {
    (cx + i as i32 % LEVEL, cy + i as i32 / LEVEL)
}

/// Whether cell `c` lies in chunk `(l, x, y)`.
pub fn in_chunk(c: Grid, (l, x, y): Chunk) -> bool {
    (x..x + l).contains(&c.0) && (y..y + l).contains(&c.1)
}

/// Whether two chunks share any cell.
pub fn chunks_overlap((la, xa, ya): Chunk, (lb, xb, yb): Chunk) -> bool {
    xa < xb + lb && xb < xa + la && ya < yb + lb && yb < ya + la
}

/// Depth by which LOD vertices inside the loaded square are sunk (game units).
const SINK: f32 = 2000.0;

/// The loaded cells to cut out of a chunk: chunk-to-world transform, fully drawn cells.
pub type Trim<'a> = (&'a Affine3A, &'a HashSet<Grid>);

/// A drawable copy of a terrain chunk shape: up normals and east tangents so the
/// model-space normal map shades it (module docs), or `None` for the untextured shape.
/// With `trim`, the triangles that lie entirely inside the loaded cells are dropped and
/// vertices inside them are sunk by [`SINK`], so the triangles crossing their edge slope
/// down under the loaded terrain instead of poking through it. Open edges get skirts
/// `skirt` deep (0: none).
pub fn terrain_mesh(mesh: &Mesh, trim: Option<Trim>, skirt: f32) -> Option<Mesh> {
    let Some(VertexAttributeValues::Float32x3(pos)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION) else { return None };
    mesh.attribute(Mesh::ATTRIBUTE_UV_0)?;
    let mut idx: Vec<u32> = match mesh.indices()? {
        Indices::U32(i) => i.clone(),
        Indices::U16(i) => i.iter().map(|&v| v as u32).collect(),
    };
    let mut new_pos = pos.clone();
    if let Some((to_world, full)) = trim {
        let from_world = to_world.inverse();
        let mut within = Vec::with_capacity(pos.len());
        for (p, out) in pos.iter().zip(&mut new_pos) {
            let w = to_world.transform_point3(Vec3::from_array(*p));
            let i = inside(w, full);
            within.push(i);
            if i {
                *out = from_world.transform_point3(w - Vec3::Z * SINK).to_array();
            }
        }
        idx = idx.chunks(3).filter(|t| t.iter().any(|&v| !within[v as usize])).flatten().copied().collect();
        if idx.is_empty() {
            return None;
        }
    }
    let mut out = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
    for (id, values) in mesh.attributes() {
        out.insert_attribute(*id, values.clone());
    }
    let first_skirt = new_pos.len();
    let mut copies: Vec<usize> = Vec::new();
    if skirt > 0.0 {
        for (a, b) in open_edges(&idx) {
            let (a2, b2) = ((new_pos.len()) as u32, (new_pos.len() + 1) as u32);
            for v in [a, b] {
                let p = new_pos[v as usize];
                new_pos.push([p[0], p[1], p[2] - skirt]);
                copies.push(v as usize);
            }
            // Faces outwards: a → b runs with the mesh on the left (as lodgen.rs).
            idx.extend_from_slice(&[a, a2, b2, a, b2, b]);
        }
    }
    if !copies.is_empty() {
        // The hanging vertices repeat their edge vertex's attributes (UVs).
        let used: Vec<usize> = (0..first_skirt).chain(copies.iter().copied()).collect();
        for (id, values) in mesh.attributes() {
            out.insert_attribute(*id, gather(values, &used));
        }
    }
    let n = new_pos.len();
    out.insert_attribute(Mesh::ATTRIBUTE_POSITION, new_pos);
    // Model space is game space here (the chunk's transforms only translate it).
    out.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0, 0.0, 1.0]; n]);
    // Bitangent = w × (normal × tangent) = up × east = north.
    out.insert_attribute(Mesh::ATTRIBUTE_TANGENT, vec![[1.0, 0.0, 0.0, 1.0]; n]);
    out.insert_indices(Indices::U32(idx));
    Some(out)
}

/// Edges used by one triangle only, in that triangle's winding order (the triangle on
/// the left of a → b for counter-clockwise triangles), in a stable order.
fn open_edges(idx: &[u32]) -> Vec<(u32, u32)> {
    let mut count: HashMap<(u32, u32), u32> = HashMap::new();
    for t in idx.as_chunks::<3>().0 {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            *count.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    let mut out = Vec::new();
    for t in idx.as_chunks::<3>().0 {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            if count[&(a.min(b), a.max(b))] == 1 {
                out.push((a, b));
            }
        }
    }
    out
}

/// Whether [`terrain_mesh`] draws a shape with this mesh: positions, UVs and a triangle
/// list (the untextured water shape has no UVs).
fn drawable(mesh: &Mesh) -> bool {
    matches!(mesh.attribute(Mesh::ATTRIBUTE_POSITION), Some(VertexAttributeValues::Float32x3(_))) && mesh.attribute(Mesh::ATTRIBUTE_UV_0).is_some() && mesh.indices().is_some()
}

/// Where a terrain shape's diffuse texture stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Diffuse {
    /// In the image store: the shape draws textured.
    Ready,
    /// Named, not in the image store yet (decoded on a worker, put in by the main thread);
    /// the renderer skips such a material until it is.
    Loading,
    /// None: not named, or it failed to load (cached, not tried again). The material
    /// would draw with Bevy's white fallback image.
    Missing,
}

pub fn diffuse_of(material: Option<&NifMaterial>, images: &Assets<Image>) -> Diffuse {
    match material.map(|m| &m.base.base_color_texture) {
        // Not in the store yet (a model's materials go in with it).
        None => Diffuse::Loading,
        Some(None) => Diffuse::Missing,
        Some(Some(h)) if images.contains(h.id()) => Diffuse::Ready,
        Some(Some(_)) => Diffuse::Loading,
    }
}

/// Where a game terrain chunk's textures stand, its model prepared (#3096, module docs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Surface {
    /// Every shape it draws has its diffuse.
    Ready,
    /// A shape's diffuse is on its way: not spawned yet, the old chunks stay drawn.
    Pending,
    /// Nothing to draw: no textured shape, or every one cut out by the loaded cells.
    Empty,
    /// A shape it draws has no diffuse: drawn with the fallback colour (why).
    Failed(String),
}

/// The surface of a chunk whose drawable shapes are `shapes`. `cut_away`: the loaded cells
/// cut every triangle of the shape out, so it draws nothing whatever its textures (asked
/// only of shapes not ready).
pub fn surface<S>(shapes: &[S], diffuse: impl Fn(&S) -> Diffuse, cut_away: impl Fn(&S) -> bool) -> Surface {
    let mut drawn = false;
    let mut loading = false;
    let mut missing = false;
    for s in shapes {
        let d = diffuse(s);
        if d != Diffuse::Ready && cut_away(s) {
            continue;
        }
        drawn = true;
        loading |= d == Diffuse::Loading;
        missing |= d == Diffuse::Missing;
    }
    if loading {
        Surface::Pending
    } else if missing {
        Surface::Failed("a shape it draws has no diffuse texture (none named, or it failed to load)".into())
    } else if drawn {
        Surface::Ready
    } else {
        Surface::Empty
    }
}

/// [`surface`] of a game chunk's prepared model, drawn with the fully drawn cells `trim`
/// cut out (`None`: whole).
pub fn chunk_surface(model: &PreparedModel, materials: &Assets<NifMaterial>, images: &Assets<Image>, trim: Option<&HashSet<Grid>>) -> Surface {
    let shapes: Vec<&PreparedShape> = model.shapes.iter().filter(|s| s.cpu.as_deref().is_some_and(drawable)).collect();
    surface(
        &shapes,
        |s| diffuse_of(materials.get(&s.material), images),
        |s| {
            let (Some(full), Some(m)) = (trim, s.cpu.as_deref()) else { return false };
            terrain_mesh(m, Some((&(model.root * s.transform), full)), 0.0).is_none()
        },
    )
}

/// Whether a chunk with this surface is spawned now (and so counts as covering the chunks
/// it replaces): all but one whose diffuse is still on its way (#3096).
pub fn admit(surface: &Surface) -> bool {
    *surface != Surface::Pending
}

/// Whether the chosen chunks over outgoing chunk `o` are all spawned (`spawned`): only
/// then does it go.
pub fn covered(o: Chunk, chosen: &[Chunk], spawned: impl Fn(&Chunk) -> bool) -> bool {
    chosen.iter().filter(|&&ch| chunks_overlap(ch, o)).all(spawned)
}

/// The material a terrain shape whose diffuse is missing is drawn with (#3096): its own,
/// with the generated LOD's colour for a missing base texture (`lodgen::NO_BASE_SRGB`, as
/// terrain.rs draws one) as its base colour and no base texture, instead of white.
pub fn fallback_material(m: &NifMaterial) -> NifMaterial {
    let mut f = m.clone();
    let [r, g, b] = lodgen::NO_BASE_SRGB;
    f.base.base_color = Color::srgba(r, g, b, m.base.base_color.alpha());
    f.base.base_color_texture = None;
    f
}

/// A new fallback copy of material `src` ([`fallback_material`]) for one spawned shape:
/// its handle is the copy's only owner, so the copy (and the textures it holds) goes with
/// the entity, and nothing outlives the source material's own eviction.
pub fn fallback_for(materials: &mut Assets<NifMaterial>, src: &Handle<NifMaterial>) -> Option<Handle<NifMaterial>> {
    let f = materials.get(src).map(fallback_material)?;
    Some(materials.add(f))
}

/// A material's base colour (sRGB) and base texture, for the log.
pub fn describe_base(m: &StandardMaterial) -> String {
    let c = m.base_color.to_srgba();
    let tex = if m.base_color_texture.is_some() { "a base texture" } else { "no base texture" };
    format!("base colour sRGB {:.2} {:.2} {:.2}, {tex}", c.red, c.green, c.blue)
}

/// "<path>: <error>" for a diffuse a model named and could not load (`path`, resolved as
/// the texture cache resolves it): the error the cache reported for it, if any.
pub fn texture_failure(failures: &[String], path: &str) -> String {
    let prefix = format!("{}: ", path.to_ascii_lowercase());
    failures.iter().rev().find(|f| f.to_ascii_lowercase().starts_with(&prefix)).cloned().unwrap_or_else(|| format!("{path}: not loaded"))
}

/// The masks of the level-4 squares holding `cells` (cell, fully drawn; on the grid from
/// `o`): cells fully drawn, cells drawn at all (bit `y * 4 + x`, [`chunk_bit`]).
pub fn block_masks(cells: &[(Grid, bool)], o: Grid) -> HashMap<Grid, (u16, u16)> {
    let mut masks: HashMap<Grid, (u16, u16)> = HashMap::new();
    for &(c, full) in cells {
        let (ch, bit) = chunk_bit(c, o);
        let m = masks.entry(ch).or_default();
        m.1 |= bit;
        if full {
            m.0 |= bit;
        }
    }
    masks
}

/// Roughness and dielectric reflectance shared by loaded terrain (`terrain.rs`),
/// distant LOD terrain chunks (both generated and game-shipped), and unflagged distant
/// LOD object blocks (rocks, cliffs, buildings, and static LOD trees) under Physical
/// lighting (#6158) [design]. Reflectance 0.2 keeps Bevy's grazing Fresnel `f90` near
/// 0.32 instead of the ~0.81 produced by the near-object unflagged default (0.32).
pub const LOD_TERRAIN_ROUGHNESS: f32 = nvf_assets::nif_surface_blend::LAND_PERCEPTUAL_ROUGHNESS;
pub const LOD_TERRAIN_REFLECTANCE: f32 = nvf_assets::nif_surface_blend::LAND_REFLECTANCE;

/// Whether an unflagged distant LOD material (terrain chunk or object block) still needs
/// its Physical matte roughness floor and reflectance cap (#6158).
pub fn lod_surface_needs_matte(mat: &NifMaterial, physical: bool) -> bool {
    physical
        && mat.base.specular_texture.is_none()
        && mat.extension.emissive_rule.w < 0.5
        && mat.base.metallic == 0.0
        && (mat.base.perceptual_roughness < LOD_TERRAIN_ROUGHNESS
            || mat.base.reflectance > LOD_TERRAIN_REFLECTANCE)
}

/// Apply the Physical matte roughness floor and reflectance cap to an unflagged distant
/// LOD material without altering its `depth_bias` or normal-map Y orientation (#6158).
/// Leaves display-value lighting untouched (`physical == false`) and respects
/// specular-masked, metallic, or authored PBR materials.
pub fn apply_lod_matte_surface(mat: &mut NifMaterial, physical: bool) {
    if lod_surface_needs_matte(mat, physical) {
        mat.base.perceptual_roughness = mat.base.perceptual_roughness.max(LOD_TERRAIN_ROUGHNESS);
        mat.base.reflectance = mat.base.reflectance.min(LOD_TERRAIN_REFLECTANCE);
    }
}

/// Whether a game-shipped LOD terrain chunk's material still needs its terrain overrides
/// (`depth_bias`, model-space normal Y orientation and, under Physical lighting, the
/// LOD-terrain mark for the macro/strata breakup (#6176) and matte roughness/reflectance,
/// #6158).
pub fn lod_terrain_material_needs_setup(mat: &NifMaterial, physical: bool) -> bool {
    mat.base.depth_bias == 0.0
        || mat.base.flip_normal_map_y
        || (physical && !mat.extension.lod_terrain)
        || lod_surface_needs_matte(mat, physical)
}

/// Apply the terrain surface overrides to a game-shipped LOD terrain chunk material (#6158).
/// Leaves display-value lighting untouched (`physical == false`) and respects specular-masked
/// or authored PBR materials. The LOD-terrain mark is part of the pipeline key
/// (`NifSurfaceKey`), so it is set under Physical lighting only, the one mode that reads it:
/// under display-value lighting a chunk keeps the pipeline of any other surface like it.
pub fn apply_lod_terrain_surface(mat: &mut NifMaterial, physical: bool) {
    mat.base.depth_bias = -50.0;
    mat.base.flip_normal_map_y = false;
    if physical {
        mat.extension.lod_terrain = true;
    }
    apply_lod_matte_surface(mat, physical);
}

/// A square's object block split by cell: by the block's own segments (module docs),
/// which keep every object whole. A shape without usable segments is split by triangle
/// instead, each going to the cell holding its centre (triangles reaching past the
/// square go to the nearest edge cell).
pub fn split_block(model: &PreparedModel, chunk: Grid, meshes: &mut Assets<Mesh>) -> Pieces {
    let mut out: Pieces = vec![Vec::new(); CELLS];
    for s in &model.shapes {
        let Some(m) = s.cpu.as_deref() else { continue };
        let st = model.root * s.transform;
        let t = Transform::from_matrix(Mat4::from(st));
        let parts = split_by_segment(m, &s.segments).unwrap_or_else(|| split_by_cell(m, &st, chunk));
        for (i, part) in parts.into_iter().enumerate() {
            if let Some(p) = part {
                out[i].push((meshes.add(p), s.material.clone(), t));
            }
        }
    }
    out
}

/// The cell of a level-4 square (as an index into its masks) that segment `i` of its
/// object block holds: cell (i / 4, i mod 4), x first (module docs).
pub fn segment_cell(i: usize) -> usize {
    let l = LEVEL as usize;
    (i % l) * l + i / l
}

/// A triangle-list mesh split by its shape's segments (`segments`: triangle ranges, one
/// per cell in [`segment_cell`] order), each part keeping only the vertices it uses.
/// `None` when the shape has no segments, more of them than the square has cells, or
/// they reach past the mesh's triangles.
pub fn split_by_segment(mesh: &Mesh, segments: &[std::ops::Range<usize>]) -> Option<Vec<Option<Mesh>>> {
    if segments.is_empty() || segments.len() > CELLS {
        return None;
    }
    let idx: Vec<u32> = match mesh.indices()? {
        Indices::U32(i) => i.clone(),
        Indices::U16(i) => i.iter().map(|&v| v as u32).collect(),
    };
    let mut out: Vec<Option<Mesh>> = vec![None; CELLS];
    for (i, r) in segments.iter().enumerate() {
        let tris = idx.get(3 * r.start..3 * r.end)?;
        if !tris.is_empty() {
            out[segment_cell(i)] = Some(submesh(mesh, tris));
        }
    }
    Some(out)
}

/// A triangle-list mesh split by the cells of `chunk` its triangles' centres fall in
/// (`to_world`: mesh to game space), each part keeping only the vertices it uses.
pub fn split_by_cell(mesh: &Mesh, to_world: &Affine3A, (cx, cy): Grid) -> Vec<Option<Mesh>> {
    let mut tris: Vec<Vec<u32>> = vec![Vec::new(); CELLS];
    if let Some(VertexAttributeValues::Float32x3(pos)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION) {
        let idx: Vec<u32> = match mesh.indices() {
            Some(Indices::U32(i)) => i.clone(),
            Some(Indices::U16(i)) => i.iter().map(|&v| v as u32).collect(),
            None => (0..pos.len() as u32).collect(),
        };
        for t in idx.as_chunks::<3>().0 {
            let c = t.iter().map(|&v| to_world.transform_point3(Vec3::from_array(pos[v as usize]))).sum::<Vec3>() / 3.0;
            let x = ((c.x / CELL_SIZE).floor() as i32 - cx).clamp(0, LEVEL - 1);
            let y = ((c.y / CELL_SIZE).floor() as i32 - cy).clamp(0, LEVEL - 1);
            tris[(y * LEVEL + x) as usize].extend_from_slice(t);
        }
    }
    tris.into_iter().map(|t| (!t.is_empty()).then(|| submesh(mesh, &t))).collect()
}

/// The part of `mesh` drawn by the triangles `tris`, with only the vertices they use.
fn submesh(mesh: &Mesh, tris: &[u32]) -> Mesh {
    let mut remap: HashMap<u32, u32> = HashMap::new();
    let mut used: Vec<usize> = Vec::new();
    let idx: Vec<u32> = tris
        .iter()
        .map(|&v| {
            *remap.entry(v).or_insert_with(|| {
                used.push(v as usize);
                used.len() as u32 - 1
            })
        })
        .collect();
    let mut out = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
    for (id, values) in mesh.attributes() {
        out.insert_attribute(*id, gather(values, &used));
    }
    out.insert_indices(Indices::U32(idx));
    out
}

/// The values of the vertices `used`, in that order.
fn gather(values: &VertexAttributeValues, used: &[usize]) -> VertexAttributeValues {
    use VertexAttributeValues as V;
    macro_rules! pick {
        ($($v:ident),*) => {
            match values {
                $(V::$v(a) => V::$v(used.iter().map(|&i| a[i]).collect()),)*
            }
        };
    }
    pick!(
        Uint8, Uint8x2, Uint8x4, Sint8, Sint8x2, Sint8x4, Unorm8, Unorm8x2, Unorm8x4, Snorm8, Snorm8x2, Snorm8x4, Uint16,
        Uint16x2, Uint16x4, Sint16, Sint16x2, Sint16x4, Unorm16, Unorm16x2, Unorm16x4, Snorm16, Snorm16x2, Snorm16x4,
        Float16, Float16x2, Float16x4, Float32, Float32x2, Float32x3, Float32x4, Uint32, Uint32x2, Uint32x3, Uint32x4,
        Sint32, Sint32x2, Sint32x3, Sint32x4, Float64, Float64x2, Float64x3, Float64x4, Unorm8x4Bgra,
        Unorm10_10_10_2
    )
}
