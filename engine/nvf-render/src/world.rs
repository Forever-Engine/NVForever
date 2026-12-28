//! Shared world data, coordinate transforms, and render-side streaming snapshot (#9331).
//!
//! `WorldData` owns the leaked load order, schema, and `WorldIndex` shared across both
//! `nvf-render` and `nvforever`. `RenderWorldView` is synced by `nvforever::world` from
//! `Streamer` so rendering subsystems can inspect interior/exterior state and loaded cell
//! coordinates without depending on `Streamer`.

use bevy::math::Affine3A;
use bevy::prelude::*;
use fnv_esm::{LoadOrder, Plugin as EsmPlugin, Schema as EsmSchema};
use fnv_world::imposter::ImposterRegions;
use fnv_world::placed::{placement, Placement};
use fnv_world::transform::ref_rotation;
use fnv_world::{cell_of, WorldIndex};
use std::collections::{HashMap, HashSet};
use std::f32::consts::FRAC_PI_2;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, RwLock};

/// The key of an interior's one cell in `Streamer::loaded`.
pub const INTERIOR_KEY: (i32, i32) = (i32::MIN, i32::MIN);

#[derive(Resource)]
pub struct WorldData {
    /// Leaked (they live for the whole run) so `nvf-play` and `nvf-render` can share them.
    pub lo: &'static LoadOrder<'static>,
    pub schema: &'static EsmSchema,
    pub index: &'static WorldIndex,
    pub world: u32,
    /// The worldspace's persistent references by the grid square they stand in.
    pub persistent_by_grid: HashMap<(i32, i32), Vec<u32>>,
    /// Regions with imposter lists (imposters.rs).
    pub imposters: &'static ImposterRegions,
    /// Regions with weather lists (sky.rs `weather_region`).
    pub weather_regions: &'static [fnv_world::sky::RegionWeather],
    /// Plugins left out of the load order, one line each; logged once the log is up.
    pub dropped_plugins: Vec<String>,
}

#[cfg(feature = "test-support")]
pub mod test_support {
    use super::LoadOrder;

    pub fn bos_session_seed() -> u64 {
        super::bos_session_seed()
    }

    pub fn build_bos_table(lo: &LoadOrder, sources: &[(String, String)], seed: u64) -> fnv_world::BosTable {
        super::build_bos_table(lo, sources, seed)
    }
}

/// Per-session random seed for Base Object Swapper `chanceR(...)` rolls [design].
fn bos_session_seed() -> u64 {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let mut h = RandomState::new().build_hasher();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0u128, |d| d.as_nanos());
    h.write_u128(nanos);
    h.write_u32(std::process::id());
    h.finish()
}

fn build_bos_table(lo: &LoadOrder, bos_sources: &[(String, String)], random_seed: u64) -> fnv_world::BosTable {
    fnv_world::BosTable::load_from_sources(
        lo,
        bos_sources.iter().map(|(name, text)| (name.as_str(), text.as_str())),
    )
    .with_random_seed(random_seed)
}

impl WorldData {
    pub fn open_from_plugins(
        schema_dir: &Path,
        plugins: Vec<EsmPlugin>,
        dropped_plugins: Vec<String>,
        world: &str,
        bos_sources: Vec<(String, String)>,
        merge_region_lists: bool,
        bos_seed: Option<u64>,
    ) -> Result<WorldData, String> {
        let schema: &'static EsmSchema =
            Box::leak(Box::new(EsmSchema::load_dir(schema_dir).map_err(|e| format!("{}: {e}", schema_dir.display()))?));
        let plugins: &'static [EsmPlugin] = Box::leak(plugins.into_boxed_slice());
        let lo: &'static LoadOrder<'static> = Box::leak(Box::new(LoadOrder::new(plugins).map_err(|e| e.to_string())?));
        let mut built = WorldIndex::build(lo, schema);
        if merge_region_lists {
            built.set_merge_region_lists(true);
            info!("hNVSE: bMergeRegionLists=1 enabled (merging exterior CELL XCLR region lists across overrides)");
        }
        if !bos_sources.is_empty() {
            let bos = build_bos_table(lo, &bos_sources, bos_seed.unwrap_or_else(bos_session_seed));
            let rep = bos.report();
            if rep.files_loaded > 0 {
                info!(
                    "base object swapper: {} file(s), {} form rule(s), {} reference rule(s), {} skipped",
                    rep.files_loaded,
                    rep.form_rules,
                    rep.reference_rules,
                    rep.total_skipped(),
                );
                for note in &rep.notes {
                    info!("base object swapper: {note}");
                }
            }
            built.apply_bos(bos);
        }
        let index: &'static WorldIndex = Box::leak(Box::new(built));
        let w = index.world_by_name(world).ok_or_else(|| format!("no worldspace {world}"))?;
        let imposters: &'static ImposterRegions = Box::leak(Box::new(ImposterRegions::build(lo, schema)));
        let weather_regions: &'static [fnv_world::sky::RegionWeather] =
            Box::leak(fnv_world::sky::region_weathers(lo, schema).into_boxed_slice());
        let mut data = WorldData {
            lo,
            schema,
            index,
            world: w.form_id,
            persistent_by_grid: HashMap::new(),
            imposters,
            weather_regions,
            dropped_plugins,
        };
        data.set_world(w.form_id);
        Ok(data)
    }

    /// Draw worldspace `world` (FormID): index its persistent references by grid square.
    pub fn set_world(&mut self, world: u32) {
        self.world = world;
        self.persistent_by_grid.clear();
        let pc = self.index.worldspaces.get(&world).and_then(|w| w.persistent_cell).and_then(|c| self.index.cells.get(&c));
        for &r in pc.map_or(&[][..], |c| &c.refs) {
            if let Some(p) = self.index.placement(self.lo, self.schema, r) {
                self.persistent_by_grid.entry(cell_of(p.position[0], p.position[1])).or_default().push(r);
            }
        }
    }

    pub fn grid_cell(&self, g: (i32, i32)) -> Option<&fnv_world::Cell> {
        let w = self.index.worldspaces.get(&self.world)?;
        self.index.cells.get(w.grid.get(&g)?)
    }

    /// The LAND of grid square `g` and of the eight around it.
    pub fn land_ids(&self, g: (i32, i32)) -> fnv_world::land_surface::LandIds {
        fnv_world::land_surface::land_ids(g, |n| self.grid_cell(n).and_then(|c| c.land))
    }

    /// The landscape surface of grid square `g` as this run draws and collides it.
    pub fn land_surface(&self, g: (i32, i32)) -> Option<fnv_world::land_surface::Surface> {
        fnv_world::land_surface::load_surface(self.lo, self.schema, &self.land_ids(g), nvf_base::smooth_terrain::spec())
    }

    /// Whether a reference is enabled at the start of a game.
    pub fn enabled(&self, p: &Placement, depth: usize) -> bool {
        enabled(self.lo, self.schema, p, depth)
    }
}

/// [`WorldData::enabled`] from the load order (for worker threads).
pub fn enabled(lo: &LoadOrder, schema: &EsmSchema, p: &Placement, depth: usize) -> bool {
    if p.deleted() {
        return false;
    }
    match p.enable_parent {
        None => !p.initially_disabled(),
        Some(_) if depth > 16 => false,
        Some((parent, opposite)) => match placement(lo, schema, parent) {
            Some(pp) => enabled(lo, schema, &pp, depth + 1) != opposite,
            None => !opposite && !p.initially_disabled(),
        },
    }
}

/// Marks the root that maps game space (Z up) to Bevy space (Y up).
#[derive(Component)]
pub struct WorldRoot;

/// The second world root for seamless doors.
#[derive(Component)]
pub struct StagedRoot;

/// What tells the staged place's entities from the current place's.
pub type StagedHold<'w, 's> = (Query<'w, 's, Entity, (With<StagedRoot>, With<Children>)>, Query<'w, 's, &'static ChildOf>);

#[derive(Component)]
pub struct CellEntity;

/// A SpeedTree reference drawn as a billboard; `face_billboards` keeps it facing the camera.
#[derive(Component)]
pub struct TreeBillboard;

/// Game space → Bevy space.
pub fn game_to_bevy() -> Transform {
    Transform::from_rotation(Quat::from_rotation_x(-FRAC_PI_2))
}

/// Bevy-space position → game-space position.
pub fn bevy_to_game(p: Vec3) -> Vec3 {
    Vec3::new(p.x, -p.z, p.y)
}

/// Narrow read-only snapshot of `nvforever::world::Streamer` synced each frame for
/// rendering subsystems in `nvf-render` (#9331).
#[derive(Resource, Default, Debug, Clone)]
pub struct RenderWorldView {
    pub interior: Option<u32>,
    pub settled: bool,
    pub radius: i32,
    pub arrival: Option<(i32, i32)>,
    pub loaded: HashSet<(i32, i32)>,
}

/// Game-space affine transform of a placed reference.
pub fn ref_affine(p: &Placement) -> Affine3A {
    let m = Mat3::from_cols_array(&ref_rotation(p.rotation)).transpose();
    Affine3A::from_mat3_translation(m * p.scale, Vec3::from_array(p.position))
}

/// Whether a placed reference is drawn with its cell (not an imposter, has a base model).
pub fn drawn_with_cell(p: &Placement) -> bool {
    !p.imposter && p.draws_base_model()
}

fn is_marker(path: &str) -> bool {
    let file = path.rsplit('\\').next().unwrap_or(path);
    file.starts_with("marker") || path.contains("\\markers\\")
}

static SCRIPT_MARKERS: LazyLock<RwLock<HashMap<fnv_sim::FormId, bool>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));
static SCRIPT_MARKERS_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Generation counter bumped whenever script `SetInternalMarker` overrides change.
pub fn script_markers_generation() -> u64 {
    SCRIPT_MARKERS_GENERATION.load(Ordering::Acquire)
}

/// Replace the script marker override table (called by `nvforever::world::script_markers`).
pub fn sync_script_markers_table(changes: &HashMap<u32, bool>) {
    let same = SCRIPT_MARKERS
        .read()
        .is_ok_and(|m| m.len() == changes.len() && m.iter().all(|(k, v)| changes.get(&k.0) == Some(v)));
    if !same {
        if let Ok(mut m) = SCRIPT_MARKERS.write() {
            m.clear();
            m.extend(changes.iter().map(|(&k, &v)| (fnv_sim::FormId(k), v)));
            SCRIPT_MARKERS_GENERATION.fetch_add(1, Ordering::Release);
        }
    }
}

/// Whether the base `base` with model `path` is an editor marker, not drawn.
pub fn is_drawn_marker(base: u32, path: &str) -> bool {
    SCRIPT_MARKERS
        .read()
        .ok()
        .and_then(|m| m.get(&fnv_sim::FormId(base)).copied())
        .unwrap_or_else(|| is_marker(path))
}
